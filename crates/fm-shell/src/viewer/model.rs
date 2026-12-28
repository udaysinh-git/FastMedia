//! 3D models in the viewer.
//!
//! A thread reads the file and copies it to the GPU, see [`load`]. The interface thread keeps the
//! camera, and [`ModelSurface`] draws again only when something has changed.

use fm_core::tune;
use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use fm_3d::{GpuModel, Lighting, Look, ModelSurface, Posed, RenderError, Renderer, Shading};
use fm_config::Settings;
use fm_core::{Cancel, DecodeError, FormatId, GridSource as _, ItemId, Location, MediaKind, VPath};
use fm_engine::{Engine, ItemView, Servers};
use fm_gpu::{GpuContext, Rect, wgpu};
use fm_model::glam::{Vec2, Vec3};
use fm_model::{Aabb, Orbit, Scene, Unit, UpAxis, Warning, notch, size_text};
use fm_motion::{Animated, MotionMode, Rest, Step, tokens};
use fm_scene::{DrawCx, FrameCx, MediaQuad, MediaSurface, Next, SurfaceFrame};
use fm_ui::widgets::Notice;
use fm_ui::{ControllerModel, t};
use winit::event::MouseButton;

use super::model_clips::Player;
use super::{SyncCx, ViewerState, controls, model_clips, model_tools, remember};
use crate::commands::{Command, Contexts};
use crate::media::{Handled, MediaView, PointerEvent, PointerKind, ViewCx};
use crate::redraw::Dirty;
use crate::state::{Mode, WindowState};

/// A wheel that has moved on to a model goes further while its notches follow this closely.
const WHEEL_CARRIES: Duration = Duration::from_millis(400);
/// A double click looks at every triangle, which takes too long above this number.
const MOST_PICKED: usize = 20_000_000;
/// A click this near to a corner means the corner. Logical pixels.
const SNAPS: f32 = 10.0;
/// The camera is there. In parts of its way.
const ARRIVED: Rest = Rest {
    distance: 0.001,
    speed: 0.05,
};

type Wake = Arc<dyn Fn() + Send + Sync>;

/// The model of a window.
#[derive(Default)]
pub(crate) struct Models {
    /// Asks for a frame from any thread.
    wake: Option<Wake>,
    open: Option<Open>,
    /// The picture view, which comes back after the model.
    parked: Option<Box<dyn MediaView>>,
    /// Their files are not wanted any more.
    ending: Vec<JoinHandle<()>>,
}

/// Where a model comes from.
#[derive(Clone)]
struct Origin {
    path: PathBuf,
    /// Set for a file on a server, whose path there is `path`.
    server: Option<(Servers, Location)>,
}

impl Origin {
    fn read(&self, cancel: &Cancel) -> Result<Scene, DecodeError> {
        let Some((servers, at)) = &self.server else {
            return fm_model::open(&self.path, cancel);
        };
        let read = |at: &Location| Ok(servers.read_whole(at, tune::MODEL_MB.bytes(), cancel)?);
        let path = at.path.to_string_lossy();
        let (folder, name) = path.rsplit_once('/').unwrap_or_default();
        let beside = |name: &str| {
            let mut parts: Vec<&str> = folder.split('/').collect();
            for part in name.split('/') {
                match part {
                    "" | "." => {}
                    ".." => drop(parts.pop()),
                    part => parts.push(part),
                }
            }
            read(&Location {
                path: VPath::remote(parts.join("/")),
                ..at.clone()
            })
        };
        fm_model::load(name, &read(at)?, &fm_model::Beside(&beside), cancel)
    }
}

struct Open {
    item: ItemId,
    path: PathBuf,
    /// Size and time of the file. A change loads it again.
    stamp: (Option<u64>, Option<i64>),
    stage: Rc<RefCell<ModelStage>>,
}

/// How a model is seen, and the moment of its clip.
pub(crate) type Seen = (Look, Option<Posed>);

/// What the commands change and the view draws.
pub(crate) struct ModelStage {
    pub look: Look,
    /// What the settings said when the model was opened.
    usual: Usual,
    up: UpAxis,
    phase: Phase,
    renderer: Option<Arc<Renderer>>,
    /// The camera still stands where the window has put it, for a view of these proportions.
    fitted: Option<f32>,
    /// The clip that it was put there for.
    framed: Option<usize>,
    glide: Option<Glide>,
    /// For a model that moves.
    pub player: Option<Player>,
    /// It turns by itself until it is touched.
    pub turns: bool,
    /// The key of its folder. `None` when nothing may be kept about it.
    folder: Option<String>,
    /// The unit that the user has named, also when it is not kept.
    pub chosen: Option<Unit>,
    /// What the numbers in the file count, as far as anybody knows.
    unit: Option<Unit>,
    /// A box with the lengths shows, and clicks set the ends of a line.
    pub measures: bool,
    /// The ends of the line, in the axes of the file.
    pub ends: Vec<Vec3>,
    /// The camera and the view of the last drawn lengths.
    measured: Option<(Orbit, Rect)>,
    /// For a picture of the model.
    gpu: Option<GpuContext>,
    canvas: [u8; 3],
}

/// The camera on its way to another place.
struct Glide {
    from: Orbit,
    to: Orbit,
    part: Animated,
}

impl Glide {
    fn new(from: Orbit, to: Orbit) -> Self {
        let mut part = Animated::new(0.0, tokens::CAMERA);
        part.set_target(1.0);
        Self { from, to, part }
    }

    /// The next place, and whether there is another one after it.
    fn step(&mut self, seconds: f32) -> (Orbit, bool) {
        let moves = self.part.step(seconds, ARRIVED);
        (self.from.toward(&self.to, self.part.value), moves)
    }
}

enum Phase {
    /// The first frame brings the GPU.
    Waiting,
    Loading {
        answer: Receiver<Result<Loaded, DecodeError>>,
        cancel: Cancel,
        thread: Option<JoinHandle<()>>,
    },
    Ready(Loaded),
    Failed(Arc<DecodeError>),
}

struct Loaded {
    scene: Arc<Scene>,
    /// How far each clip carries the model.
    reaches: Vec<Option<(Aabb, f32)>>,
    model: Arc<GpuModel>,
    renderer: Arc<Renderer>,
}

impl Models {
    pub fn set_wake(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        self.wake = Some(Arc::new(wake));
    }

    /// For the commands. `None` while no model is on screen.
    pub fn stage(&self) -> Option<std::cell::RefMut<'_, ModelStage>> {
        let stage = self.open.as_ref()?.stage.borrow_mut();
        stage.scene().is_some().then_some(stage)
    }

    /// The clip that plays, for the bar.
    pub fn playing(&self) -> Option<controls::Playing> {
        let stage = self.stage()?;
        stage.player.as_ref().map(Player::playing)
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    #[cfg(feature = "automation")]
    pub fn is_loading(&self) -> bool {
        let is_loading = |open: &Open| {
            matches!(
                open.stage.borrow().phase,
                Phase::Waiting | Phase::Loading { .. }
            )
        };
        self.open.as_ref().is_some_and(is_loading)
    }

    /// The engine decodes pictures only and calls everything else an error.
    pub fn correct(&self, item: Option<ItemId>, view: &mut ItemView) {
        let Some(open) = self.open.as_ref().filter(|open| Some(open.item) == item) else {
            return;
        };
        view.error = match &open.stage.borrow().phase {
            Phase::Failed(error) => Some(Arc::clone(error)),
            _ => None,
        };
    }

    /// Triangles, vertices, meshes and textures.
    pub fn counts(&self) -> Option<[String; 4]> {
        let stage = self.open.as_ref()?.stage.borrow();
        let scene = stage.scene()?;
        Some([
            grouped(scene.triangles()),
            grouped(scene.vertices()),
            grouped(scene.meshes.len()),
            grouped(scene.textures.len()),
        ])
    }

    /// The name of the file without its extension.
    pub fn name(&self) -> String {
        let name = self.open.as_ref().and_then(|open| open.path.file_stem());
        name.unwrap_or_default().to_string_lossy().into_owned()
    }

    /// `84.2 x 40.0 x 12.6 mm`, in the axes of the file.
    pub fn size(&self) -> Option<String> {
        let stage = self.open.as_ref()?.stage.borrow();
        let bounds = stage.scene()?.bounds;
        let size = size_text(bounds.max - bounds.min);
        Some(t!(
            "model-length",
            length = size,
            unit = unit_name(stage.unit)
        ))
    }

    /// For the title strip, the most important one last.
    pub fn stats(&self) -> Vec<String> {
        let Some([triangles, vertices, meshes, textures]) = self.counts() else {
            return Vec::new();
        };
        vec![
            t!("model-triangles", count = triangles),
            t!("model-vertices", count = vertices),
            t!("model-meshes", count = meshes),
            t!("model-textures", count = textures),
        ]
    }

    /// Views of the old device are of no use. The next one loads the model again.
    pub fn device_lost(&mut self) {
        self.parked = None;
        self.close();
    }

    fn close(&mut self) {
        if let Some(open) = self.open.take() {
            self.ending.extend(open.stage.borrow_mut().cancel());
        }
        self.ending.retain(|thread| !thread.is_finished());
    }
}

impl Drop for Models {
    /// They use the driver, which must not go away under them.
    fn drop(&mut self) {
        self.close();
        for thread in self.ending.drain(..) {
            // A panic was caught inside.
            let _ = thread.join();
        }
    }
}

/// `1234567` as `1,234,567`.
fn grouped(number: usize) -> String {
    let digits = number.to_string();
    let mut out = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// `units` until somebody knows better.
pub(crate) fn unit_name(unit: Option<Unit>) -> String {
    match unit {
        None => t!("model-units"),
        Some(Unit::Millimetre) => t!("model-unit-mm"),
        Some(Unit::Centimetre) => t!("model-unit-cm"),
        Some(Unit::Inch) => t!("model-unit-inch"),
        Some(Unit::Metre) => t!("model-unit-m"),
    }
}

pub(crate) fn light_named(word: &str) -> Option<Lighting> {
    Some(match word {
        "studio" => Lighting::Studio,
        "daylight" => Lighting::Daylight,
        "overcast" => Lighting::Overcast,
        "side" => Lighting::Side,
        _ => return None,
    })
}

pub(crate) fn shading_named(word: &str) -> Option<Shading> {
    Some(match word {
        "material" => Shading::Material,
        "clay" => Shading::Clay,
        "normals" => Shading::Normals,
        "checker" => Shading::Checker,
        _ => return None,
    })
}

/// Light, shading and ground of the settings.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Usual {
    lighting: Lighting,
    shading: Shading,
    grid: bool,
    flat: bool,
}

impl Usual {
    fn of(settings: &Settings) -> Self {
        Self {
            lighting: light_named(&settings.text("model.light")).unwrap_or_default(),
            shading: shading_named(&settings.text("model.shading")).unwrap_or_default(),
            grid: settings.is_on("model.grid"),
            flat: settings.text("model.projection") == "parallel",
        }
    }

    fn look(self) -> Look {
        Look {
            lighting: self.lighting,
            shading: self.shading,
            grid: self.grid,
            camera: Orbit::new(self.flat),
            ..Look::default()
        }
    }
}

impl ModelStage {
    /// `old` keeps the choices that are not about one file, until the settings change.
    fn new(old: Option<(Look, Usual)>, usual: Usual, folder: Option<String>) -> Self {
        let old = match old {
            Some((look, before)) if before == usual => look,
            _ => usual.look(),
        };
        Self {
            look: Look {
                camera: Orbit::new(old.camera.flat),
                light_turn: 0.0,
                ..old
            },
            usual,
            up: UpAxis::Y,
            phase: Phase::Waiting,
            renderer: None,
            fitted: None,
            glide: None,
            player: None,
            framed: None,
            turns: false,
            folder,
            chosen: None,
            unit: None,
            measures: false,
            ends: Vec::new(),
            measured: None,
            gpu: None,
            canvas: [0; 3],
        }
    }

    pub fn unit(&self) -> Option<Unit> {
        self.unit
    }

    /// The key under which the choice of a unit is kept.
    pub fn folder(&self) -> Option<&str> {
        self.folder.as_deref()
    }

    /// What a picture of the model needs, and the colour behind it.
    pub fn shot(&self) -> Option<(GpuContext, Arc<GpuModel>, Seen, [u8; 3])> {
        let Phase::Ready(loaded) = &self.phase else {
            return None;
        };
        let model = Arc::clone(&loaded.model);
        let posed = self.player.as_ref().and_then(Player::posed);
        let seen = (self.look, posed.cloned());
        Some((self.gpu.clone()?, model, seen, self.canvas))
    }

    fn scene(&self) -> Option<&Arc<Scene>> {
        match &self.phase {
            Phase::Ready(loaded) => Some(&loaded.scene),
            _ => None,
        }
    }

    fn cancel(&mut self) -> Option<JoinHandle<()>> {
        match &mut self.phase {
            Phase::Loading { cancel, thread, .. } => {
                cancel.cancel();
                thread.take()
            }
            _ => None,
        }
    }

    /// Shows all of the model from the first direction again.
    pub fn reset(&mut self, viewport: Rect) {
        let camera = Orbit::new(self.look.camera.flat);
        self.look.light_turn = 0.0;
        self.turns = false;
        self.show_all(camera, viewport);
    }

    /// Shows all of the model from this side, in radians.
    pub fn view_from(&mut self, yaw: f32, pitch: f32, viewport: Rect) {
        let mut camera = self.look.camera;
        (camera.yaw, camera.pitch) = (yaw, pitch);
        self.turns = false;
        self.show_all(camera, viewport);
    }

    /// Moves back until all of the model is in view.
    fn show_all(&mut self, mut camera: Orbit, viewport: Rect) {
        let aspect = aspect(viewport);
        self.fit(&mut camera, aspect);
        self.go_to(camera);
        self.fitted = Some(aspect);
        self.framed = self.player.as_ref().map(Player::clip);
    }

    fn fit(&self, camera: &mut Orbit, aspect: f32) {
        let Phase::Ready(loaded) = &self.phase else {
            return;
        };
        // All that the clip shows, so that nothing leaves the window while it plays.
        let clip = self.player.as_ref().map(Player::clip);
        let reach = clip.and_then(|clip| *loaded.reaches.get(clip)?);
        let (bounds, radius) = reach.unwrap_or((loaded.scene.bounds, loaded.scene.radius));
        let middle = self.look.root.transform_point3(bounds.middle());
        camera.frame(middle, radius, aspect);
    }

    /// Shows all of the model from where the camera is, at once.
    fn frame(&mut self, viewport: Rect) {
        let Some(scene) = self.scene().cloned() else {
            return;
        };
        let aspect = aspect(viewport);
        let root = self.up.to_y_up();
        self.look.root = root;
        self.look.bounds = scene.bounds.moved(&root);
        let mut camera = self.look.camera;
        if let Some(glide) = self.glide.take() {
            camera = glide.to;
        }
        self.fit(&mut camera, aspect);
        self.look.camera = camera;
        self.fitted = Some(aspect);
        self.framed = self.player.as_ref().map(Player::clip);
    }

    fn go_to(&mut self, camera: Orbit) {
        self.glide = Some(Glide::new(self.look.camera, camera));
    }

    /// Changes the camera by hand, so a new size of the window leaves it alone.
    pub fn move_camera(&mut self, change: impl FnOnce(&mut Orbit)) {
        self.glide = None;
        self.turns = false;
        change(&mut self.look.camera);
        self.fitted = None;
    }

    /// With or without perspective. The middle of the view keeps its size.
    pub fn switch_perspective(&mut self) {
        if let Some(glide) = self.glide.take() {
            self.look.camera = glide.to;
        }
        self.look.camera.flat = !self.look.camera.flat;
    }

    /// Once per frame. `round` is the time of a full turn in seconds. Returns whether the camera
    /// moves on.
    fn step(&mut self, step: Step, round: impl FnOnce() -> f64) -> bool {
        if let Some(glide) = &mut self.glide {
            let (camera, moves) = glide.step(step.movement());
            self.look.camera = camera;
            if !moves {
                self.glide = None;
            }
            return true;
        }
        if self.turns {
            let part = step.dt / (round() as f32).max(0.1);
            let camera = &mut self.look.camera;
            camera.yaw = (camera.yaw - part * std::f32::consts::TAU) % std::f32::consts::TAU;
        }
        self.turns
    }

    /// Towards what is under the pointer, or towards the middle.
    pub fn dolly(&mut self, notches: f32, at: Option<[f32; 2]>, viewport: Rect) {
        self.move_camera(|camera| {
            let toward = match at {
                Some(at) => {
                    camera.on_pivot_plane(&camera.ray(inside(at, viewport), size(viewport)))
                }
                None => camera.pivot,
            };
            camera.dolly(notches, toward);
        });
    }

    /// Turns around the point of the model under the pointer from now on, or shows all of it when
    /// there is only the background.
    pub fn frame_part(&mut self, at: [f32; 2], viewport: Rect) {
        match self.touch(at, viewport) {
            Some(touch) => {
                let point = self.look.root.transform_point3(touch.point);
                let mut camera = self.look.camera;
                camera.pivot = point;
                camera.dolly(5.0, point);
                self.turns = false;
                self.go_to(camera);
                self.fitted = None;
            }
            None => {
                self.turns = false;
                self.show_all(self.look.camera, viewport);
            }
        }
    }

    /// The part of the model under a place in the window.
    fn touch(&self, at: [f32; 2], viewport: Rect) -> Option<fm_model::Touch> {
        let scene = self.scene()?;
        let ray = self.look.camera.ray(inside(at, viewport), size(viewport));
        let back = self.look.root.inverse();
        let ray = fm_model::Ray {
            origin: back.transform_point3(ray.origin),
            direction: back.transform_vector3(ray.direction),
        };
        let posed = self.player.as_ref().and_then(Player::posed);
        let pose = posed.map(|posed| &*posed.pose);
        (scene.triangles() <= MOST_PICKED)
            .then(|| scene.hit(&ray, pose))
            .flatten()
    }

    /// Sets an end of the measured line. A third one begins the next line.
    fn mark(&mut self, at: [f32; 2], viewport: Rect, scale: f32) {
        let Some(touch) = self.touch(at, viewport) else {
            return;
        };
        let (root, size) = (self.look.root, size(viewport));
        let pointer = inside(at, viewport);
        let far = |point: &Vec3| {
            let place = self
                .look
                .camera
                .project(root.transform_point3(*point), size);
            place.map_or(f32::INFINITY, |place| place.distance(pointer))
        };
        let near = touch.corners.into_iter();
        let near = near.min_by(|a, b| far(a).total_cmp(&far(b)));
        let near = near.filter(|corner| far(corner) <= SNAPS * scale);
        if self.ends.len() >= 2 {
            self.ends.clear();
        }
        self.ends.push(near.unwrap_or(touch.point));
    }

    pub fn switch_measure(&mut self) {
        self.measures = !self.measures;
        self.ends.clear();
    }

    pub fn switch_up_axis(&mut self, viewport: Rect) {
        self.up = match self.up {
            UpAxis::Y => UpAxis::Z,
            UpAxis::Z => UpAxis::Y,
        };
        self.frame(viewport);
    }

    fn start(&mut self, gpu: &GpuContext, origin: Origin, wake: Option<Wake>) {
        let (send, answer) = channel();
        let cancel = Cancel::new();
        let (gpu, stop, renderer) = (gpu.clone(), cancel.clone(), self.renderer.take());
        let work = move || {
            let load = AssertUnwindSafe(|| load(&gpu, renderer, &origin, &stop));
            let loaded = catch_unwind(load).unwrap_or(Err(DecodeError::Crashed));
            // Nobody waits any more when this fails.
            let _ = send.send(loaded);
            if let Some(wake) = wake {
                wake();
            }
        };
        let thread = std::thread::Builder::new().name("model".into()).spawn(work);
        self.phase = match thread {
            Ok(thread) => Phase::Loading {
                answer,
                cancel,
                thread: Some(thread),
            },
            Err(error) => Phase::Failed(Arc::new(error.into())),
        };
    }

    /// Takes in what the thread has sent. Returns true when there is something new to show.
    fn receive(&mut self, viewport: Rect) -> bool {
        let Phase::Loading { answer, .. } = &self.phase else {
            return false;
        };
        let answer = match answer.try_recv() {
            Ok(answer) => answer,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Err(DecodeError::Crashed),
        };
        self.phase = match answer {
            Ok(loaded) => {
                self.up = loaded.scene.up;
                self.renderer = Some(Arc::clone(&loaded.renderer));
                Phase::Ready(loaded)
            }
            Err(error) => {
                tracing::info!(%error, "cannot show a model");
                Phase::Failed(Arc::new(error))
            }
        };
        self.frame(viewport);
        true
    }

    fn missing_textures(&self) -> usize {
        let is_texture = |warning: &&Warning| matches!(warning, Warning::MissingTexture(_));
        let warnings = self.scene().map(|scene| &scene.warnings);
        warnings.map_or(0, |warnings| warnings.iter().filter(is_texture).count())
    }
}

fn load(
    gpu: &GpuContext,
    renderer: Option<Arc<Renderer>>,
    origin: &Origin,
    cancel: &Cancel,
) -> Result<Loaded, DecodeError> {
    let begun = Instant::now();
    let path = &origin.path;
    let scene = origin.read(cancel)?;
    let read = begun.elapsed();
    for warning in &scene.warnings {
        tracing::info!(?warning, path = %path.display(), "a model is not complete");
    }
    let refused = |error: RenderError| match error {
        RenderError::Cancelled => DecodeError::Cancelled,
        RenderError::TooLarge { needed, allowed } => DecodeError::TooLarge { needed, allowed },
        error => {
            tracing::error!(%error, "cannot draw a model");
            let format = FormatId::from_name(&path.to_string_lossy());
            DecodeError::unsupported(format.unwrap_or(FormatId::Unknown), error.to_string())
        }
    };
    let renderer = renderer.filter(|renderer| renderer.generation == gpu.generation);
    let renderer = match renderer {
        Some(renderer) => renderer,
        None => Arc::new(Renderer::new(gpu).map_err(refused)?),
    };
    let model = GpuModel::new(gpu, &renderer, &scene, cancel).map_err(refused)?;
    let reaches = scene.reaches(cancel);
    tracing::debug!(?read, all = ?begun.elapsed(), "a model is ready");
    Ok(Loaded {
        reaches,
        scene: Arc::new(scene),
        model: Arc::new(model),
        renderer,
    })
}

fn aspect(viewport: Rect) -> f32 {
    viewport.width.max(1.0) / viewport.height.max(1.0)
}

fn size(viewport: Rect) -> Vec2 {
    Vec2::new(viewport.width, viewport.height)
}

/// From the window to the view.
fn inside([x, y]: [f32; 2], viewport: Rect) -> Vec2 {
    Vec2::new(x - viewport.x, y - viewport.y)
}

/// Lets go of the model, for instance because the browser is shown.
pub(super) fn leave(viewer: &mut ViewerState) {
    if viewer.model.open.is_none() {
        return;
    }
    viewer.model.close();
    if viewer
        .view
        .as_ref()
        .is_some_and(|view| view.kind() == MediaKind::Model)
    {
        viewer.view = viewer.model.parked.take();
    }
    viewer.shown = None;
}

type Stamp = (Option<u64>, Option<i64>);

/// The file in focus when it is a model.
fn wanted(window: &WindowState, engine: &Engine) -> Option<(ItemId, Origin, Stamp)> {
    let item = window.focus.filter(|_| window.mode != Mode::Browser)?;
    let set = engine.snapshot(window.set?)?;
    let row = set.row(item).filter(|row| row.kind == MediaKind::Model)?;
    let at = set.store.location(item.slot)?;
    if at.member.is_some() {
        return None;
    }
    let origin = match at.path.as_local() {
        Some(path) => Origin {
            path: path.to_owned(),
            server: None,
        },
        None => Origin {
            path: at.path.to_string_lossy().into_owned().into(),
            server: Some((engine.servers(), at)),
        },
    };
    Some((item, origin, (row.size, row.mtime_ns)))
}

/// Shows what is in focus. Returns false when that is no model.
pub(super) fn sync(window: &mut WindowState, cx: &SyncCx<'_>) -> bool {
    let wanted = wanted(window, cx.engine);
    let viewer = &mut window.viewer;
    let Some((item, origin, stamp)) = wanted else {
        leave(viewer);
        return false;
    };
    let path = origin.path.clone();
    let is_model = |view: &dyn MediaView| view.kind() == MediaKind::Model;
    let has_view = viewer.view.as_ref().is_some_and(|view| is_model(&**view));
    let known = viewer.model.open.as_mut().filter(|open| {
        // The second pass of a listing fills in size and time, which is no change of the file.
        let is_same = |old: Option<i64>, new: Option<i64>| old.is_none() || old == new;
        let (size, time) = open.stamp;
        open.path == path
            && is_same(
                size.map(|size| size as i64),
                stamp.0.map(|size| size as i64),
            )
            && is_same(time, stamp.1)
    });
    let is_known = match known {
        Some(open) => {
            open.item = item;
            open.stamp = stamp;
            true
        }
        None => false,
    };
    if !is_known || !has_view {
        // It would put its own view back.
        #[cfg(feature = "video")]
        super::video::step_aside(viewer);
        let old = viewer.model.open.as_ref().map(|open| {
            let stage = open.stage.borrow();
            let renderer = match &stage.phase {
                Phase::Ready(loaded) => Some(Arc::clone(&loaded.renderer)),
                _ => stage.renderer.clone(),
            };
            ((stage.look, stage.usual), renderer)
        });
        viewer.model.close();
        let (look, renderer) = old.map_or((None, None), |(look, renderer)| (Some(look), renderer));
        let folder = window
            .settings
            .history
            .0
            .then(|| remember::folder_key(&path));
        let mut stage = ModelStage::new(look, Usual::of(&window.settings), folder.flatten());
        stage.renderer = renderer;
        let stage = Rc::new(RefCell::new(stage));
        let view = ModelView {
            stage: Rc::clone(&stage),
            surface: ModelSurface::default(),
            origin,
            wake: viewer.model.wake.clone(),
            wheel: Some(cx.now),
            moved_on: false,
        };
        let old = viewer.view.replace(Box::new(view));
        if let Some(old) = old.filter(|old| !is_model(&**old)) {
            viewer.model.parked = Some(old);
        }
        viewer.model.open = Some(Open {
            item,
            path,
            stamp,
            stage,
        });
        viewer.shown = None;
        // The picture view would show it again for a moment.
        viewer.stage.borrow_mut().picture = None;
        window.dirty |= Dirty::CHROME | Dirty::MEDIA;
    }
    let Some(open) = &viewer.model.open else {
        return true;
    };
    let mut stage = open.stage.borrow_mut();
    stage.canvas = cx.canvas;
    if stage.receive(cx.viewport) {
        window.dirty |= Dirty::CHROME | Dirty::MEDIA;
        let may_move = cx.step.mode == MotionMode::On;
        stage.turns = may_move && window.settings.is_on("model.turntable");
        let plays = may_move && window.settings.is_on("model.autoplay");
        stage.player = stage.scene().and_then(|scene| Player::new(scene, plays));
        let missing = stage.missing_textures();
        if missing > 0 {
            let text = t!("model-missing-textures", count = missing.to_string());
            viewer.about_item = Some(Notice::new(text));
        }
    }
    if stage.scene().is_some() {
        viewer.shown = Some(item);
        let is_other = |fitted: f32| (fitted - aspect(cx.viewport)).abs() > 1e-4;
        let clip = stage.player.as_ref().map(Player::clip);
        let is_other_clip = stage.fitted.is_some() && stage.framed != clip;
        if is_other_clip || stage.fitted.is_some_and(is_other) {
            stage.frame(cx.viewport);
            window.dirty |= Dirty::MEDIA;
        }
        let unit = model_tools::unit(&stage, &open.path, &window.settings);
        if std::mem::replace(&mut stage.unit, unit) != unit {
            window.dirty |= Dirty::CHROME;
        }
        let round = || window.settings.number("model.turntable_seconds");
        if stage.step(cx.step, round) {
            window.dirty |= Dirty::MEDIA | Dirty::FLIGHT;
        }
        let player = stage.player.as_mut();
        if player.is_some_and(|player| player.step(cx.now)) {
            window.dirty |= Dirty::MEDIA | Dirty::FLIGHT;
        }
        // The lengths go along with the model.
        let place = stage.measures.then_some((stage.look.camera, cx.viewport));
        if std::mem::replace(&mut stage.measured, place) != place {
            window.dirty |= Dirty::CHROME;
        }
    }
    true
}

/// Turns gestures into movements of the camera and draws the model.
struct ModelView {
    stage: Rc<RefCell<ModelStage>>,
    surface: ModelSurface,
    origin: Origin,
    wake: Option<Wake>,
    /// The last notch that belonged to the way here.
    wheel: Option<Instant>,
    /// The next item was asked for, and this view is still there.
    moved_on: bool,
}

impl MediaView for ModelView {
    fn kind(&self) -> MediaKind {
        MediaKind::Model
    }

    fn surface(&mut self) -> &mut dyn MediaSurface {
        self
    }

    fn quad(&self) -> Option<MediaQuad> {
        self.surface.quad()
    }

    fn contexts(&self) -> Contexts {
        Contexts::MODEL
    }

    fn command(&mut self, _: &Command, _: &mut ViewCx<'_>) -> Handled {
        Handled::No
    }

    fn pointer(&mut self, event: &PointerEvent, cx: &mut ViewCx<'_>) -> Handled {
        let mut stage = self.stage.borrow_mut();
        let height = cx.viewport.height;
        let modifiers = event.modifiers;
        match event.kind {
            PointerKind::Wheel { x: 0, y } if modifiers.is_empty() || modifiers.control_key() => {
                let mut carried = self
                    .wheel
                    .is_some_and(|last| event.time.saturating_duration_since(last) < WHEEL_CARRIES);
                if tune::WHEEL_ALWAYS_MOVES.is_on() {
                    self.moved_on &= carried;
                    carried = true;
                }
                if carried && modifiers.is_empty() {
                    self.wheel = Some(event.time);
                    if !std::mem::replace(&mut self.moved_on, true) {
                        let forward = (y < 0) != tune::REVERSE_WHEEL.is_on();
                        let way = if forward { "nav.next" } else { "nav.previous" };
                        cx.commands.push(Command::new(way));
                    }
                    return Handled::Yes;
                }
                self.wheel = None;
                stage.dolly(y as f32, Some(event.position), cx.viewport);
            }
            PointerKind::Click(MouseButton::Left) if stage.measures => {
                stage.mark(event.position, cx.viewport, cx.scale);
                *cx.dirty |= Dirty::CHROME;
            }
            // Its two clicks have set two ends.
            PointerKind::DoubleClick(MouseButton::Left) if stage.measures => {}
            PointerKind::DragStart(MouseButton::Left | MouseButton::Right) => {}
            PointerKind::DragEnd(MouseButton::Left | MouseButton::Right) => return Handled::Yes,
            PointerKind::Drag {
                button: MouseButton::Left,
                delta: [x, _],
            } if modifiers.alt_key() => {
                stage.look.light_turn += x / height.max(1.0) * std::f32::consts::TAU;
            }
            PointerKind::Drag { button, delta }
                if button == MouseButton::Right || modifiers.shift_key() =>
            {
                stage.move_camera(|camera| camera.pan(delta.into(), height));
            }
            PointerKind::Drag {
                button: MouseButton::Left,
                delta,
            } => {
                let way = if tune::MODEL_DRAG.choice() == 1 {
                    -1.0
                } else {
                    1.0
                };
                let delta = delta.map(|side| side * way);
                stage.move_camera(|camera| camera.turn(delta.into(), height));
            }
            PointerKind::Scroll { delta } => {
                stage.move_camera(|camera| camera.turn(delta.into(), height));
            }
            PointerKind::Pinch { factor } if factor > 0.0 => {
                // A notch makes everything larger by this factor.
                let notches = -factor.ln() / notch().ln();
                stage.dolly(notches, Some(event.position), cx.viewport);
            }
            _ => return Handled::No,
        }
        *cx.dirty |= Dirty::MEDIA;
        Handled::Yes
    }

    fn controller(&self) -> ControllerModel {
        let stage = self.stage.borrow();
        if stage.scene().is_none() {
            return ControllerModel::default();
        }
        let mut bar = model_tools::bar(&stage);
        model_clips::add(&mut bar, stage.player.as_ref());
        bar
    }
}

impl MediaSurface for ModelView {
    fn prepare(&mut self, cx: &mut FrameCx<'_>) -> Next {
        // A frame was drawn, so the item in focus is the one of this view.
        self.moved_on = false;
        let mut stage = self.stage.borrow_mut();
        if matches!(stage.phase, Phase::Waiting) {
            stage.gpu = Some(cx.gpu.clone());
            stage.start(cx.gpu, self.origin.clone(), self.wake.clone());
        }
        let model = match &stage.phase {
            Phase::Ready(loaded) => Some(Arc::clone(&loaded.model)),
            _ => None,
        };
        self.surface.show(model, stage.look);
        let posed = stage.player.as_ref().and_then(Player::posed);
        self.surface.pose(posed.cloned());
        self.surface.prepare(cx)
    }

    fn frame(&self) -> Option<SurfaceFrame> {
        self.surface.frame()
    }

    /// The compositor draws [`MediaView::quad`].
    fn draw(&self, _: &mut wgpu::RenderPass<'_>, _: &DrawCx<'_>) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_top_view_is_there_after_the_length_of_the_movement() {
        let mut top = Orbit::new(false);
        (top.yaw, top.pitch) = (0.0, 90.0_f32.to_radians());
        let mut glide = Glide::new(Orbit::default(), top);
        let mut camera = glide.from;
        for _ in 0..30 {
            camera = glide.step(0.01).0;
        }
        assert!(
            top.pitch - camera.pitch < 2.0_f32.to_radians(),
            "{camera:?}"
        );
        for _ in 0..40 {
            camera = glide.step(0.01).0;
        }
        assert_eq!(camera, top);
        // With reduced motion the time of a step has no end.
        let mut glide = Glide::new(Orbit::default(), top);
        assert_eq!(glide.step(f32::INFINITY), (top, false));
    }

    #[test]
    fn long_numbers_are_grouped() {
        let texts = [0, 999, 1000, 1_234_567].map(grouped);
        assert_eq!(texts, ["0", "999", "1,000", "1,234,567"]);
    }
}
