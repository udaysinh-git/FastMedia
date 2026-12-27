use std::error::Error;
use std::sync::Arc;

use winit::dpi::PhysicalSize;
use winit::window::Window;

use crate::redraw::Dirty;

/// Ends the event loop and the program. Lost surfaces and full queues are not errors: handle them
/// in the presenter or answer [`Presented::Busy`].
pub type PresentError = Box<dyn Error + Send + Sync>;

/// What the loop knows about the frame it asks for.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    /// Never zero in either direction.
    pub size: PhysicalSize<u32>,
    pub scale: f64,
    /// sRGB colour behind the media.
    pub canvas: [u8; 3],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presented {
    /// The final frame: the picture, or what is shown when there is none.
    Picture,
    /// A frame with a stand-in, such as the thumbnail of the file. A better one follows.
    Preview,
    /// A frame with the canvas colour only.
    Canvas,
    /// No frame, try again soon: the swapchain timed out.
    Busy,
    /// No frame, because the window is covered. Not every system reports the end of that, so the
    /// loop asks again now and then.
    Occluded,
    /// No frame, and none before `poll` reports a change: there is no device yet.
    NotReady,
}

/// Draws into the window. The loop calls it on its own thread only.
///
/// Work on other threads ends with [`Waker::wake`](crate::Waker::wake), after which the loop calls
/// `poll`.
pub trait Presenter {
    /// Hands over the window, which is still hidden.
    fn attach(&mut self, window: Arc<Window>) -> Result<(), PresentError>;

    /// Collects what other threads have finished and says what has to be drawn again. The window
    /// stays hidden until this reports [`Dirty::MEDIA`] or 100 ms have passed.
    fn poll(&mut self) -> Result<Dirty, PresentError>;

    /// Draws and presents one frame. Call `Window::pre_present_notify` right before the present and
    /// only then: on Wayland it holds back redraws until a frame has arrived.
    fn present(&mut self, frame: &Frame) -> Result<Presented, PresentError>;
}
