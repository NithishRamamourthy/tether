//! Something that a viewer shows and controls other than another device's session: a phone's app
//! over its debugging, for one. The viewer's window, decoder and sound stay the same.

use crate::Sample;
use crate::clock::Ns;
use crate::picture::{EncodedFrame, Size};
use proto::wire::InputEvent;
use std::pin::Pin;
use std::sync::Arc;

/// Where a source puts what it gets. Nothing here waits.
pub trait Screen: Send + Sync {
    /// The next picture to decode, whose last byte arrived at `received`.
    fn picture(&self, frame: EncodedFrame, received: Ns);
    /// The next moments of sound.
    fn sound(&self, samples: &[Sample]);
    /// What the window is called.
    fn title(&self, title: &str);
    /// Without its pointer, the window sends how far the mouse goes instead of where it is.
    fn pointer(&self, _is_shown: bool) {}
}

/// Ends with nothing if whoever shows it is done, or with what a person can be told.
pub type Running = Pin<Box<dyn Future<Output = Result<(), String>> + Send>>;

pub trait Source: Send + Sync {
    /// Runs once, until it ends by itself or is dropped.
    fn run(self: Arc<Self>, screen: Arc<dyn Screen>) -> Running;
    /// Never waits.
    fn input(&self, events: &[InputEvent]);
    /// The decoder lost its way: the next picture must not need earlier ones.
    fn refresh(&self);
    /// The window has room for this much now. A source that cannot change ignores it.
    fn resized(&self, size: Size);
}
