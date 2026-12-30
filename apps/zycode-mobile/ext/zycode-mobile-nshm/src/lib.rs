//! The Rust of the phone app: the interface of `zycode_client::phone` for TSX, the key store and
//! the screen lock of Android, and the reader of QR codes. It holds no rules of its own: they are
//! in `zycode-client`, with their tests.

#[cfg(target_os = "android")]
mod android;
#[cfg(not(target_os = "android"))]
mod elsewhere;
mod qr;

use std::future::Future;
use std::sync::{Arc, OnceLock};

use nsh_core::geometry::DevicePixels;
use nsh_core::prelude::*;
use nsh_extra::camera::{self, PhotoRequest};
use serde::Serialize;
use tokio::runtime::Runtime;
use zycode_client::phone::{self, AnswerError, NotConfirmed, Watch};

#[cfg(target_os = "android")]
use android as system;
#[cfg(not(target_os = "android"))]
use elsewhere as system;

#[native_module("zycode-mobile-nshm")]
fn native(registry: &mut Registry) {
    registry.module::<Phone>().class::<Session>();
}

/// The longer side of a photo, in pixels.
const PHOTO: i32 = 2_048;

fn runtime() -> &'static Runtime {
    static RUNTIME: OnceLock<Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        let mut runtime = tokio::runtime::Builder::new_multi_thread();
        let runtime = runtime.worker_threads(2).enable_all().build();
        runtime.expect("the threads of the app")
    })
}

/// Run `work` away from the thread of the screen.
async fn away<T, F>(work: F) -> Result<T, JsError>
where
    T: Send + 'static,
    F: Future<Output = Result<T, JsError>> + Send + 'static,
{
    let done = runtime().spawn(work).await;
    done.unwrap_or_else(|error| Err(JsError::Error(error.to_string())))
}

fn said(error: impl std::fmt::Display) -> JsError {
    JsError::Error(error.to_string())
}

fn json(value: &impl Serialize) -> Result<String, JsError> {
    serde_json::to_string(value).map_err(said)
}

/// The computers of this phone. It is made on the first use, away from the thread of the screen.
fn phone() -> Result<phone::Phone, JsError> {
    static PHONE: OnceLock<phone::Phone> = OnceLock::new();
    if let Some(phone) = PHONE.get() {
        return Ok(phone.clone());
    }
    let made = system::phone().map_err(JsError::Error)?;
    Ok(PHONE.get_or_init(|| made).clone())
}

/// The paired computers.
#[module]
pub struct Phone;

#[module]
impl Phone {
    /// The names of the paired computers, as JSON (`string[]`).
    pub async fn computers() -> Result<String, JsError> {
        away(async {
            let known = phone()?.computers().map_err(said)?;
            let names: Vec<_> = known.into_iter().map(|computer| computer.name).collect();
            json(&names)
        })
        .await
    }

    /// The computer that a pairing link names. The user must see it before `pair`: any page can
    /// open a link.
    pub fn computer_of(link: String) -> Result<String, JsError> {
        phone::computer_of(link.trim()).map_err(said)
    }

    /// Pairs with the computer that made the link. Resolves with its name on this phone.
    pub async fn pair(link: String) -> Result<String, JsError> {
        away(async move {
            let computer = phone()?.pair(link.trim()).await.map_err(said)?;
            Ok(computer.name)
        })
        .await
    }

    /// Removes the computer and the key for it from this phone. The computer goes on to list the
    /// phone until its user removes it there.
    pub async fn forget(computer: String) -> Result<bool, JsError> {
        away(async move { phone()?.forget(&computer).map_err(said) }).await
    }

    /// The sessions of a computer, as JSON (`Listed[]` of src/types.ts).
    pub async fn sessions(computer: String) -> Result<String, JsError> {
        away(async move {
            let listed = phone()?.computer(&computer).sessions().await;
            json(&listed.map_err(said)?)
        })
        .await
    }

    /// Opens a new session in a folder of the computer. Resolves with its id.
    pub async fn start(computer: String, cwd: String) -> Result<String, JsError> {
        away(async move {
            let started = phone()?.computer(&computer).start(&cwd).await;
            started.map_err(said)
        })
        .await
    }

    /// Takes a photo with the camera of the system, and reads the pairing link in it. Resolves with
    /// null when the user closed the camera, and with `""` when the photo has no link. The `code` of
    /// the error is `no-camera` or `no-permission`.
    pub async fn scan() -> Result<Option<String>, JsError> {
        let mut wanted = PhotoRequest::default();
        wanted.max_dimension = Some(DevicePixels(PHOTO));
        let photo = camera::take_photo(wanted).await.map_err(|error| {
            let code = match error.code.as_deref() {
                Some(camera::UNAVAILABLE) => "no-camera",
                Some(camera::DENIED) => "no-permission",
                _ => return said(error),
            };
            said(error).with_code(code)
        })?;
        let Some(photo) = photo else {
            return Ok(None);
        };
        away(async move {
            let link = qr::read(&photo.data).map_err(JsError::Error)?;
            Ok(Some(link.unwrap_or_default()))
        })
        .await
    }

    /// The memory that the app holds, in bytes. The monitor of NSH does not measure on Android.
    pub fn memory() -> f64 {
        // "VmRSS:	   12345 kB"
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        let mut lines = status.lines();
        let held = lines.find_map(|line| line.strip_prefix("VmRSS:"));
        let kilobytes = held.and_then(|held| held.trim().strip_suffix(" kB")?.parse::<f64>().ok());
        kilobytes.unwrap_or(0.0) * 1024.0
    }
}

/// A session on the screen. `dispose()` ends it.
#[class]
pub struct Session {
    watch: Arc<Watch>,
}

/// A call of `next` that waits also holds the watch.
impl Drop for Session {
    fn drop(&mut self) {
        self.watch.close();
    }
}

#[class]
impl Session {
    /// Without a computer: the test of a long answer (`Phone::rehearse` of `zycode-client`).
    pub fn new(computer: Option<String>, session: Option<String>) -> Result<Self, JsError> {
        let phone = phone()?;
        let _threads = runtime().enter();
        let watch = match (computer, session) {
            (Some(computer), Some(session)) => phone.computer(&computer).watch(&session),
            _ => phone.rehearse(),
        };
        Ok(Self {
            watch: Arc::new(watch),
        })
    }

    /// Resolves with the next change of the screen, as JSON (`Change` of src/types.ts), or with
    /// null when the session is disposed.
    pub async fn next(this: Instance<Self>) -> Result<Option<String>, JsError> {
        let watch = this.with(|session| Arc::clone(&session.watch));
        away(async move { watch.next().await.map(|change| json(&change)).transpose() }).await
    }

    /// The user looks at the app again.
    pub fn wake(&self) {
        self.watch.wake();
    }

    /// Sends what the user wrote.
    pub async fn send(this: Instance<Self>, text: String) -> Result<(), JsError> {
        let watch = this.with(|session| Arc::clone(&session.watch));
        away(async move { watch.send(&text).await.map_err(said) }).await
    }

    /// Ends the turn.
    pub async fn stop(this: Instance<Self>) -> Result<(), JsError> {
        let watch = this.with(|session| Arc::clone(&session.watch));
        away(async move { watch.stop().await.map_err(said) }).await
    }

    /// Answers an approval, after the owner of the phone confirmed on the screen lock. Resolves
    /// with `false` when somebody answered before. The `code` of the error: `cancelled`,
    /// `no-screen-lock` or `gone`.
    pub async fn answer(
        this: Instance<Self>,
        request: String,
        option: String,
        title: String,
    ) -> Result<bool, JsError> {
        let watch = this.with(|session| Arc::clone(&session.watch));
        away(async move {
            let answer = watch.answer(&request, &option, &title).await;
            answer.map_err(|error| {
                let code = match &error {
                    AnswerError::NotConfirmed(NotConfirmed::Cancelled) => "cancelled",
                    AnswerError::NotConfirmed(NotConfirmed::NoScreenLock) => "no-screen-lock",
                    AnswerError::Gone => "gone",
                    _ => return said(error),
                };
                said(error).with_code(code)
            })
        })
        .await
    }
}
