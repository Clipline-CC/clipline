//! Previews for the custom-game window picker. One worker thread owns the
//! picker's D3D device and serves requests in order, so at most one native
//! capture runs at a time.

use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use clipline_capture::windows::d3d11;
use clipline_capture::windows::window_preview::capture_window_preview;

const PREVIEW_WIDTH: u32 = 320;
const PREVIEW_HEIGHT: u32 = 180;
const PREVIEW_DEVICE_IDLE: Duration = Duration::from_secs(15);
/// Frame wait per window; readback and encoding come on top (~50 ms).
const PREVIEW_TIMEOUT: Duration = Duration::from_millis(750);

struct Request {
    handle: isize,
    process_id: u32,
    reply: Sender<Option<String>>,
}

/// A PNG data URL previewing the window, or `None` when the picker should
/// show the app icon instead. Validate the handle/process pair first.
pub(crate) fn window_preview_data_url(handle: isize, process_id: u32) -> Option<String> {
    let (reply, response) = mpsc::channel();
    worker()
        .lock()
        .ok()?
        .send(Request {
            handle,
            process_id,
            reply,
        })
        .ok()?;
    response.recv().ok().flatten()
}

fn worker() -> &'static Mutex<Sender<Request>> {
    static WORKER: OnceLock<Mutex<Sender<Request>>> = OnceLock::new();
    WORKER.get_or_init(|| {
        let (requests, inbox) = mpsc::channel::<Request>();
        std::thread::Builder::new()
            .name("clipline-window-previews".into())
            .spawn(move || {
                serve_previews(
                    inbox,
                    PREVIEW_DEVICE_IDLE,
                    || match d3d11::create_device() {
                        Ok((device, _)) => Some(device),
                        Err(error) => {
                            tracing::warn!(event = "window_preview_device_failed", error = %error);
                            None
                        }
                    },
                    |device, request| {
                        let preview = device.and_then(|device| {
                            capture_window_preview(
                                device,
                                request.handle,
                                request.process_id,
                                PREVIEW_WIDTH,
                                PREVIEW_HEIGHT,
                                PREVIEW_TIMEOUT,
                            )
                            .unwrap_or_else(|error| {
                                tracing::debug!(event = "window_preview_failed", error = %error);
                                None
                            })
                        });
                        let url = preview
                            .and_then(|thumbnail| {
                                crate::game_icon::encode_rgba_png(
                                    thumbnail.width,
                                    thumbnail.height,
                                    &thumbnail.rgba,
                                )
                            })
                            .map(|png| crate::game_icon::png_data_url(&png));
                        let _ = request.reply.send(url);
                    },
                );
            })
            .expect("spawn window preview worker");
        Mutex::new(requests)
    })
}

fn serve_previews<T, R>(
    inbox: mpsc::Receiver<R>,
    idle: Duration,
    create_device: impl Fn() -> Option<T>,
    mut serve: impl FnMut(Option<&T>, R),
) {
    let mut device = None;
    loop {
        let request = match if device.is_some() {
            inbox.recv_timeout(idle)
        } else {
            inbox
                .recv()
                .map_err(|_| mpsc::RecvTimeoutError::Disconnected)
        } {
            Ok(request) => request,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                device = None;
                continue;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        if device.is_none() {
            device = create_device();
        }
        serve(device.as_ref(), request);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn slice3_idle_preview_worker_drops_and_lazily_recreates_its_device() {
        struct Device(usize, Sender<usize>);
        impl Drop for Device {
            fn drop(&mut self) {
                let _ = self.1.send(self.0);
            }
        }

        let (sender, inbox) = mpsc::channel::<Sender<usize>>();
        let (events, status) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let serial = Cell::new(0);
            serve_previews(
                inbox,
                Duration::from_millis(25),
                || {
                    serial.set(serial.get() + 1);
                    Some(Device(serial.get(), events.clone()))
                },
                |device, reply| reply.send(device.unwrap().0).unwrap(),
            );
        });
        let (reply, response) = mpsc::channel();
        let wait = Duration::from_secs(2);
        sender.send(reply.clone()).unwrap();
        assert_eq!(response.recv_timeout(wait), Ok(1));
        assert_eq!(status.recv_timeout(wait), Ok(1));
        sender.send(reply).unwrap();
        assert_eq!(response.recv_timeout(wait), Ok(2));
        drop(sender);
        worker.join().unwrap();
        assert_eq!(status.recv_timeout(wait), Ok(2));
    }
}
