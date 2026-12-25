//! What follows a lost graphics device: another device, and the committed
//! scene in a new renderer on it (#12697). A driver's reset or update loses
//! every device on the card, and the game goes on beside it.
//!
//! The output's thread finds the loss and makes the other device
//! ([`SceneDriver::device`]): it alone draws to something made on the
//! device. The runtime hears of it ([`SceneDriver::take_news`]) and hands
//! over the whole scene. Until the output comes for that, whoever else takes
//! the scene still finds the old renderer, so nothing is drawn with things of
//! two devices.

use std::time::Duration;

use super::SceneDriver;
use crate::{Gpu, Instant};

/// How long apart the tries for another device are: a driver being
/// replaced has none for some seconds.
const RETRY: Duration = Duration::from_secs(1);
/// How long no other device may come before the renderer gives up.
const GIVE_UP: Duration = Duration::from_secs(20);
/// Losses within [`OFTEN_WITHIN`] after which the renderer gives up: what it
/// draws loses the device, and would again.
const OFTEN: usize = 4;
const OFTEN_WITHIN: Duration = Duration::from_secs(60);

/// What the runtime hears of a lost device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeviceNews {
    /// Another device waits for the whole scene
    /// ([`SceneDriver::rebaseline`]); why the old one was lost.
    Another(String),
    /// Nothing will be drawn any more, and why.
    Gone(String),
}

#[derive(Default)]
pub(super) struct Lost {
    state: State,
    news: Option<DeviceNews>,
    /// When the devices of the last minute were lost.
    losses: Vec<Instant>,
}

#[derive(Default)]
enum State {
    /// The device draws, or its loss was not seen yet.
    #[default]
    Drawing,
    /// No other device was had yet, since when, and when to try again.
    Looking(Instant, Instant),
    /// The other device waits for the scene.
    Made(Box<Gpu>),
    /// The scene was handed over; the output's next look puts it in place.
    Ready(Box<Gpu>),
    Gone(String),
}

impl Lost {
    /// The changes handed over wait for the other device.
    pub(super) fn holds_edits(&self) -> bool {
        matches!(self.state, State::Made(_) | State::Ready(_))
    }

    /// The whole scene was handed over.
    pub(super) fn handed_over(&mut self) {
        self.state = match std::mem::take(&mut self.state) {
            State::Made(gpu) => State::Ready(gpu),
            other => other,
        };
    }

    fn give_up(&mut self, why: String) -> String {
        crate::gpu::report(&format!("render-wgpu: {why}"));
        self.news = Some(DeviceNews::Gone(why.clone()));
        self.state = State::Gone(why.clone());
        why
    }
}

impl SceneDriver {
    /// The device to draw this frame on, for the output's own thread to ask
    /// before each: what it draws to must be made on this one
    /// ([`Gpu::is_same`]). `None` while a lost device's successor is on its
    /// way: draw nothing and ask again soon. An error once none will come,
    /// which says why.
    pub fn device(&self) -> Result<Option<Gpu>, String> {
        let gpu = self.gpu();
        let Some(why) = gpu.lost() else {
            return Ok(Some(gpu));
        };
        let now = Instant::now();
        let since = {
            let mut beside = self.beside();
            let lost = &mut beside.lost;
            if let State::Drawing = lost.state {
                lost.losses.retain(|at| now - *at < OFTEN_WITHIN);
                lost.losses.push(now);
                if lost.losses.len() >= OFTEN {
                    return Err(lost.give_up(format!(
                        "the graphics card stopped {OFTEN} times within a minute ({why})"
                    )));
                }
                lost.state = State::Looking(now, now);
            }
            match std::mem::take(&mut lost.state) {
                State::Ready(another) => {
                    lost.state = State::Ready(another.clone());
                    drop(beside);
                    self.change_to(&another);
                    return Ok(Some(*another));
                }
                State::Looking(since, next) if now >= next => {
                    lost.state = State::Looking(since, now + RETRY);
                    since
                }
                State::Gone(why) => {
                    lost.state = State::Gone(why.clone());
                    return Err(why);
                }
                waiting => {
                    lost.state = waiting;
                    return Ok(None);
                }
            }
        };
        // Made with nothing held: the runtime goes on handing over meanwhile.
        let another = gpu.again().and_then(|another| {
            // A driver being replaced can leave the software adapter alone
            // for a while; a game is not playable on it.
            if another.is_software() && !gpu.is_software() {
                return Err(crate::GpuError::NoAdapter(
                    "only a software adapter is left".to_owned(),
                ));
            }
            Ok(another)
        });
        let mut beside = self.beside();
        let lost = &mut beside.lost;
        match another {
            Ok(another) => {
                lost.state = State::Made(Box::new(another));
                lost.news = Some(DeviceNews::Another(why));
            }
            Err(error) if now - since >= GIVE_UP => {
                return Err(lost.give_up(format!(
                    "the graphics card stopped ({why}) and did not come back within {} s: {error}",
                    GIVE_UP.as_secs()
                )));
            }
            Err(_) => {}
        }
        Ok(None)
    }

    /// Puts the other device and the scene handed over for it in place of the
    /// old ones, with the scene held throughout: whoever holds it finds the
    /// device its renderer draws with ([`Self::gpu`]).
    fn change_to(&self, another: &Gpu) {
        let scene = self.lock_scene();
        *self.gpu.lock().unwrap_or_else(|held| held.into_inner()) = another.clone();
        self.beside().lost.state = State::Drawing;
        drop(self.caught_up(scene));
    }

    /// What the runtime has not heard yet of a lost device.
    pub fn take_news(&self) -> Option<DeviceNews> {
        self.beside().lost.news.take()
    }
}
