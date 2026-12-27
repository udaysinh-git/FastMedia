//! Headless GPU device and picture comparison for tests. Never shipped.

mod compare;
mod device;
mod image;
mod shaders;

pub use compare::{Limit, assert_reference, compare};
pub use device::{TEST_ADAPTER, headless, read_back, render};
pub use image::Image;
pub use shaders::check_shader;
