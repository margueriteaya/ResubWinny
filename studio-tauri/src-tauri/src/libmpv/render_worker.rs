use super::*;

/// The OpenGL route has a stricter threading contract than the normal libmpv
/// client API. This worker owns its WGL context, render context and player on
/// one dedicated thread; callers only exchange small control messages.
#[cfg(windows)]
pub struct LibMpvRenderWorker {
    sender: Sender<RenderWorkerMessage>,
    join: Option<JoinHandle<()>>,
    stats: Arc<Mutex<RenderWorkerStats>>,
}

#[cfg(windows)]
#[derive(Clone, Default)]
pub struct RenderWorkerStats {
    pub frames_rendered: u64,
    pub frames_presented: u64,
    pub presents_per_second: f64,
    pub caption_texture_uploads: u64,
    pub caption_texture_clears: u64,
    pub video_aspect: Option<f64>,
    pub surface_width: i32,
    pub surface_height: i32,
    pub decoder_mode: String,
    pub last_error: Option<String>,
}

#[cfg(all(windows, test))]
pub struct NativeRenderFrame {
    pub width: i32,
    pub height: i32,
    pub rgba: Vec<u8>,
}

#[cfg(windows)]
enum RenderWorkerMessage {
    Command(Vec<String>, Sender<Result<(), String>>),
    Time(Sender<Result<Option<f64>, String>>),
    Duration(Sender<Result<Option<f64>, String>>),
    Paused(Sender<Result<Option<bool>, String>>),
    StreamPosition(Sender<Result<Option<f64>, String>>),
    Resize(i32, i32),
    Caption(Option<CaptionOverlay>, Sender<Result<(), String>>),
    #[cfg(test)]
    Capture(Sender<Result<NativeRenderFrame, String>>),
    Stop,
}

#[cfg(windows)]
struct CaptionOverlay {
    pixels: Arc<[u8]>,
    width: i32,
    height: i32,
    x: i32,
    y: i32,
}

#[cfg(windows)]
impl LibMpvRenderWorker {
    pub fn start(
        library_path: PathBuf,
        source: PathBuf,
        hwnd: isize,
        width: i32,
        height: i32,
        frame_pool: Option<Arc<crate::preview::frame_bridge::PreviewFramePool>>,
    ) -> Result<Self, String> {
        let (sender, receiver) = mpsc::channel();
        let (ready_sender, ready_receiver) = mpsc::sync_channel(1);
        let stats = Arc::new(Mutex::new(RenderWorkerStats::default()));
        let worker_stats = stats.clone();
        let join = thread::Builder::new()
            .name("resubwinny-libmpv-render".into())
            .spawn(move || {
                render_worker_main(
                    library_path,
                    source,
                    hwnd,
                    width.max(1),
                    height.max(1),
                    frame_pool,
                    receiver,
                    ready_sender,
                    worker_stats,
                )
            })
            .map_err(|error| format!("Could not start the native libmpv render thread: {error}"))?;
        match ready_receiver.recv_timeout(Duration::from_secs(8)) {
            Ok(Ok(())) => Ok(Self {
                sender,
                join: Some(join),
                stats,
            }),
            Ok(Err(error)) => {
                let _ = join.join();
                Err(error)
            }
            Err(_) => {
                let _ = sender.send(RenderWorkerMessage::Stop);
                let _ = join.join();
                Err("Timed out while creating the native libmpv render surface.".into())
            }
        }
    }

    pub fn command(&self, arguments: &[&str]) -> Result<(), String> {
        let (reply_sender, reply_receiver) = mpsc::channel();
        let values = arguments.iter().map(|value| (*value).to_owned()).collect();
        self.sender
            .send(RenderWorkerMessage::Command(values, reply_sender))
            .map_err(|_| "The native libmpv render thread has stopped.".to_string())?;
        reply_receiver
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| "Timed out waiting for the native libmpv render thread.".to_string())?
    }

    pub fn time_seconds(&self) -> Result<Option<f64>, String> {
        let (reply_sender, reply_receiver) = mpsc::channel();
        self.sender
            .send(RenderWorkerMessage::Time(reply_sender))
            .map_err(|_| "The native libmpv render thread has stopped.".to_string())?;
        reply_receiver
            .recv_timeout(Duration::from_secs(2))
            .map_err(|_| "Timed out waiting for native player time.".to_string())?
    }

    pub fn duration_seconds(&self) -> Result<Option<f64>, String> {
        let (reply_sender, reply_receiver) = mpsc::channel();
        self.sender
            .send(RenderWorkerMessage::Duration(reply_sender))
            .map_err(|_| "The native libmpv render thread has stopped.".to_string())?;
        reply_receiver
            .recv_timeout(Duration::from_secs(2))
            .map_err(|_| "Timed out waiting for native player duration.".to_string())?
    }

    pub fn paused(&self) -> Result<Option<bool>, String> {
        let (reply_sender, reply_receiver) = mpsc::channel();
        self.sender
            .send(RenderWorkerMessage::Paused(reply_sender))
            .map_err(|_| "The native libmpv render thread has stopped.".to_string())?;
        reply_receiver
            .recv_timeout(Duration::from_secs(2))
            .map_err(|_| "Timed out waiting for native player pause state.".to_string())?
    }

    pub fn stream_position(&self) -> Result<Option<f64>, String> {
        let (reply_sender, reply_receiver) = mpsc::channel();
        self.sender
            .send(RenderWorkerMessage::StreamPosition(reply_sender))
            .map_err(|_| "The native libmpv render thread has stopped.".to_string())?;
        reply_receiver
            .recv_timeout(Duration::from_secs(2))
            .map_err(|_| "Timed out waiting for native player stream position.".to_string())?
    }

    pub fn resize(&self, width: i32, height: i32) {
        let _ = self
            .sender
            .send(RenderWorkerMessage::Resize(width.max(1), height.max(1)));
    }

    pub fn set_caption_overlay(
        &self,
        pixels: Arc<[u8]>,
        width: i32,
        height: i32,
        x: i32,
        y: i32,
    ) -> Result<(), String> {
        if width <= 0 || height <= 0 || pixels.len() != width as usize * height as usize * 4 {
            return Err("Caption overlay pixel dimensions are invalid.".into());
        }
        let (reply_sender, reply_receiver) = mpsc::channel();
        self.sender
            .send(RenderWorkerMessage::Caption(
                Some(CaptionOverlay {
                    pixels,
                    width,
                    height,
                    x,
                    y,
                }),
                reply_sender,
            ))
            .map_err(|_| "The native libmpv render thread has stopped.".to_string())?;
        reply_receiver
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| "Timed out updating the native caption texture.".to_string())?
    }

    pub fn clear_caption_overlay(&self) -> Result<(), String> {
        let (reply_sender, reply_receiver) = mpsc::channel();
        self.sender
            .send(RenderWorkerMessage::Caption(None, reply_sender))
            .map_err(|_| "The native libmpv render thread has stopped.".to_string())?;
        reply_receiver
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| "Timed out clearing the native caption texture.".to_string())?
    }

    #[cfg(test)]
    pub fn capture_frame(&self) -> Result<NativeRenderFrame, String> {
        let (reply_sender, reply_receiver) = mpsc::channel();
        self.sender
            .send(RenderWorkerMessage::Capture(reply_sender))
            .map_err(|_| "The native libmpv render thread has stopped.".to_string())?;
        reply_receiver
            .recv_timeout(Duration::from_secs(2))
            .map_err(|_| "Timed out capturing the native libmpv frame.".to_string())?
    }

    pub fn stop(mut self) {
        let _ = self.sender.send(RenderWorkerMessage::Stop);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }

    pub fn diagnostics(&self) -> RenderWorkerStats {
        self.stats
            .lock()
            .map(|stats| stats.clone())
            .unwrap_or_default()
    }
}

#[cfg(windows)]
#[allow(
    clippy::too_many_arguments,
    reason = "the render thread receives its complete immutable startup state explicitly"
)]
fn render_worker_main(
    library_path: PathBuf,
    source: PathBuf,
    hwnd: isize,
    mut width: i32,
    mut height: i32,
    frame_pool: Option<Arc<crate::preview::frame_bridge::PreviewFramePool>>,
    receiver: Receiver<RenderWorkerMessage>,
    ready: mpsc::SyncSender<Result<(), String>>,
    stats: Arc<Mutex<RenderWorkerStats>>,
) {
    // SAFETY: `hwnd` is the preview child window this worker was started
    // for, and it outlives the worker thread.
    let surface = match unsafe { crate::windows_gl::WglContext::create(hwnd) } {
        Ok(surface) => surface,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    // SAFETY: the WGL context created above is current on this thread and
    // stays current until the render context is destroyed below.
    let mut player = match unsafe {
        LibMpvPlayer::start_render(&library_path, &source, crate::windows_gl::get_proc_address)
    } {
        Ok(player) => player,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    let mut output = match crate::windows_gl::OffscreenReadback::create(width, height) {
        Ok(output) => output,
        Err(error) => {
            let _ = ready.send(Err(error));
            // SAFETY: the WGL context remains current on this thread.
            unsafe { player.destroy_render_context() };
            return;
        }
    };
    // mpv internally coalesces unchanged frames. A bounded 60 Hz pump keeps
    // video smooth without allowing control calls to move GL work off-thread.
    let interval = Duration::from_millis(16);
    let mut running = true;
    let mut caption = None;
    let mut caption_dirty = false;
    #[cfg(test)]
    let mut pending_capture = None;
    let mut video_aspect = None;
    let mut ready_sent = false;
    let mut decoder_mode = "auto-safe (requested; not yet reported)".to_owned();
    let mut next_aspect_probe = std::time::Instant::now();
    let mut startup_warmup = StartupWarmup::new();
    let render_started = std::time::Instant::now();
    while running {
        match receiver.recv_timeout(interval) {
            Ok(RenderWorkerMessage::Command(arguments, reply)) => {
                let borrowed: Vec<_> = arguments.iter().map(String::as_str).collect();
                let _ = reply.send(player.command(&borrowed));
            }
            Ok(RenderWorkerMessage::Time(reply)) => {
                let _ = reply.send(player.time_seconds());
            }
            Ok(RenderWorkerMessage::Duration(reply)) => {
                let _ = reply.send(player.duration_seconds());
            }
            Ok(RenderWorkerMessage::Paused(reply)) => {
                let _ = reply.send(player.paused());
            }
            Ok(RenderWorkerMessage::StreamPosition(reply)) => {
                let _ = reply.send(player.stream_position());
            }
            Ok(RenderWorkerMessage::Resize(next_width, next_height)) => {
                width = next_width;
                height = next_height;
                caption_dirty = true;
                if let Ok(mut stats) = stats.lock() {
                    stats.surface_width = width;
                    stats.surface_height = height;
                }
            }
            Ok(RenderWorkerMessage::Caption(next_caption, reply)) => {
                let result = match next_caption {
                    Some(overlay) => crate::windows_gl::CaptionTexture::upload(
                        caption.as_mut(),
                        &overlay.pixels,
                        overlay.width,
                        overlay.height,
                        overlay.x,
                        overlay.y,
                    )
                    .map(|texture| caption = Some(texture)),
                    None => {
                        caption = None;
                        Ok(())
                    }
                };
                if result.is_ok() {
                    caption_dirty = true;
                    if let Ok(mut stats) = stats.lock() {
                        if caption.is_some() {
                            stats.caption_texture_uploads =
                                stats.caption_texture_uploads.saturating_add(1);
                        } else {
                            stats.caption_texture_clears =
                                stats.caption_texture_clears.saturating_add(1);
                        }
                    }
                }
                let _ = reply.send(result);
            }
            #[cfg(test)]
            Ok(RenderWorkerMessage::Capture(reply)) => {
                pending_capture = Some(reply);
                caption_dirty = true;
            }
            Ok(RenderWorkerMessage::Stop) | Err(RecvTimeoutError::Disconnected) => running = false,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if !running {
            break;
        }
        if surface.make_current().is_err() {
            record_render_error(&stats, "Could not make the native WGL context current.");
            break;
        }
        if std::time::Instant::now() >= next_aspect_probe {
            video_aspect = player.video_aspect().ok().flatten();
            if let Some(actual) = player.hwdec_current() {
                decoder_mode = actual;
            }
            if let Ok(mut stats) = stats.lock() {
                stats.video_aspect = video_aspect;
            }
            next_aspect_probe = std::time::Instant::now() + Duration::from_millis(500);
        }
        // A libmpv render client opened in the paused state may expose media
        // metadata without decoding anything into the render target. Attempt to
        // decode at origin (`0s`) first so `0..1s` opening captions and `<1s`
        // recordings are preserved; only fall back to small duration-clamped
        // forward probes when `0s` yields no decoded video frame.
        if let Some(action) = startup_warmup.poll(
            std::time::Instant::now(),
            player.duration_seconds().ok().flatten(),
        ) {
            let prime_result = match action {
                WarmupAction::FrameStepAtOrigin => player.command(&["frame-step"]),
                WarmupAction::SeekAndStep(target) => {
                    let target_arg = format!("{target:.3}");
                    player
                        .command(&["seek", &target_arg, "absolute+exact"])
                        .map(|()| {
                            let _ = player.command(&["frame-step"]);
                        })
                }
            };
            startup_warmup.record_action_result(
                std::time::Instant::now(),
                action,
                prime_result.is_ok(),
            );
        }
        if let Err(error) = output.bind(width, height) {
            if !ready_sent {
                let _ = ready.send(Err(error.clone()));
                ready_sent = true;
            }
            record_render_error(&stats, &error);
            break;
        }
        // SAFETY: this thread's WGL context is current and output owns a
        // complete texture-backed framebuffer in that context.
        match unsafe {
            player.render_frame_checked(output.framebuffer(), width, height, caption_dirty)
        } {
            Ok(outcome) => {
                if outcome.mpv_updated {
                    startup_warmup.mark_frame_produced();
                }
                if outcome.rendered {
                    if let Ok(mut stats) = stats.lock() {
                        stats.frames_rendered = stats.frames_rendered.saturating_add(1);
                    }
                    if output.bind(width, height).is_err() {
                        record_render_error(
                            &stats,
                            "Could not restore the offscreen preview target.",
                        );
                        break;
                    }
                    if let Some(caption) = caption.as_ref()
                        && caption
                            .draw(crate::windows_gl::fit_video_viewport(
                                width,
                                height,
                                video_aspect,
                            ))
                            .is_err()
                    {
                        record_render_error(&stats, "Could not blend the native caption texture.");
                        break;
                    }
                    let readback = output.readback_frame();
                    let delivered_result = match (frame_pool.as_ref(), readback) {
                        (_, Err(error)) => Err(error),
                        (Some(frame_pool), Ok(Some(pixels))) => {
                            frame_pool.write_rgba(&pixels, width, height)
                        }
                        (Some(_), Ok(None)) => Ok(false),
                        (None, Ok(_)) => Ok(true),
                    };
                    let delivered = match delivered_result {
                        Ok(delivered) => delivered,
                        Err(error) => {
                            if !ready_sent {
                                let _ = ready.send(Err(error.clone()));
                                ready_sent = true;
                            }
                            record_render_error(&stats, &error);
                            break;
                        }
                    };
                    // SAFETY: called after the rendered frame has entered the PBO
                    // delivery pipeline, with the WGL context still current.
                    unsafe { player.report_swap() };
                    #[cfg(test)]
                    if let Some(reply) = pending_capture.take() {
                        let _ = reply.send(output.readback_now().map(|rgba| NativeRenderFrame {
                            width,
                            height,
                            rgba,
                        }));
                    }
                    if delivered && let Ok(mut stats) = stats.lock() {
                        stats.frames_presented = stats.frames_presented.saturating_add(1);
                    }
                    if delivered && !ready_sent {
                        let _ = ready.send(Ok(()));
                        ready_sent = true;
                    }
                    // A paused source may not produce another mpv update. Keep
                    // forcing the same composited frame until the PBO pipeline has
                    // delivered it to the shared Canvas pool.
                    caption_dirty = !delivered;
                }
            }
            Err(error) => {
                if !ready_sent {
                    let _ = ready.send(Err(error.clone()));
                    ready_sent = true;
                }
                record_render_error(&stats, &error);
                break;
            }
        }
        if let Ok(mut stats) = stats.lock() {
            stats.surface_width = width;
            stats.surface_height = height;
            stats.decoder_mode = decoder_mode.clone();
            let seconds = render_started.elapsed().as_secs_f64();
            if seconds > 0.0 {
                stats.presents_per_second = stats.frames_presented as f64 / seconds;
            }
        }
    }
    let _ = surface.make_current();
    if !ready_sent {
        let _ = ready.send(Err(
            "The native preview stopped before presenting its first video frame.".into(),
        ));
    }
    // SAFETY: the WGL context is still current here; it is only dropped
    // after this call returns.
    unsafe { player.destroy_render_context() };
}

#[cfg(windows)]
fn record_render_error(stats: &Arc<Mutex<RenderWorkerStats>>, error: &str) {
    if let Ok(mut stats) = stats.lock() {
        stats.last_error = Some(error.into());
    }
}

#[cfg(windows)]
#[derive(Debug, Clone, Copy, PartialEq)]
enum WarmupAction {
    FrameStepAtOrigin,
    SeekAndStep(f64),
}

#[cfg(windows)]
#[derive(Debug, Clone, PartialEq)]
enum WarmupState {
    WaitingForMedia,
    WaitingOriginNatural {
        deadline: std::time::Instant,
        duration: f64,
    },
    OriginStepRetryWait {
        retry_at: std::time::Instant,
        retries_left: u8,
        duration: f64,
    },
    WaitingOriginStep {
        deadline: std::time::Instant,
        duration: f64,
    },
    FallbackProbe {
        targets: Vec<f64>,
        next_index: usize,
        next_attempt_at: std::time::Instant,
        retries_left: u8,
    },
    WaitingFallbackFrame {
        targets: Vec<f64>,
        next_index: usize,
        deadline: std::time::Instant,
    },
    Primed,
    Exhausted,
}

#[cfg(windows)]
fn fallback_probe_targets(duration_seconds: f64) -> Vec<f64> {
    if !duration_seconds.is_finite() || duration_seconds <= 0.0 {
        return Vec::new();
    }
    let max_seek = (duration_seconds - 0.02).max(duration_seconds * 0.5);
    let mut targets: Vec<f64> = [0.1, 0.25, 0.5, 1.0]
        .into_iter()
        .filter(|&target| target > 0.0 && target <= max_seek && target < duration_seconds)
        .collect();
    if targets.is_empty() {
        targets = [duration_seconds * 0.25, duration_seconds * 0.5]
            .into_iter()
            .filter(|&target| target > 0.0 && target < duration_seconds)
            .collect();
    }
    targets
}

#[cfg(windows)]
struct StartupWarmup {
    state: WarmupState,
}

#[cfg(windows)]
impl StartupWarmup {
    fn new() -> Self {
        Self {
            state: WarmupState::WaitingForMedia,
        }
    }

    fn mark_frame_produced(&mut self) {
        self.state = WarmupState::Primed;
    }

    fn start_fallback(&mut self, now: std::time::Instant, duration: f64) -> Option<WarmupAction> {
        let targets = fallback_probe_targets(duration);
        let Some(&first) = targets.first() else {
            self.state = WarmupState::Exhausted;
            return None;
        };
        self.state = WarmupState::FallbackProbe {
            targets,
            next_index: 0,
            next_attempt_at: now,
            retries_left: 2,
        };
        Some(WarmupAction::SeekAndStep(first))
    }

    fn poll(&mut self, now: std::time::Instant, duration: Option<f64>) -> Option<WarmupAction> {
        match &self.state {
            WarmupState::WaitingForMedia => {
                if let Some(duration) = duration {
                    self.state = WarmupState::WaitingOriginNatural {
                        deadline: now + Duration::from_millis(100),
                        duration,
                    };
                }
                None
            }
            WarmupState::WaitingOriginNatural { deadline, .. } => {
                (now >= *deadline).then_some(WarmupAction::FrameStepAtOrigin)
            }
            WarmupState::OriginStepRetryWait { retry_at, .. } => {
                (now >= *retry_at).then_some(WarmupAction::FrameStepAtOrigin)
            }
            WarmupState::WaitingOriginStep { deadline, duration } => {
                if now >= *deadline {
                    let duration = *duration;
                    self.start_fallback(now, duration)
                } else {
                    None
                }
            }
            WarmupState::FallbackProbe {
                targets,
                next_index,
                next_attempt_at,
                ..
            } => {
                if *next_index >= targets.len() {
                    self.state = WarmupState::Exhausted;
                    None
                } else if now >= *next_attempt_at {
                    Some(WarmupAction::SeekAndStep(targets[*next_index]))
                } else {
                    None
                }
            }
            WarmupState::WaitingFallbackFrame {
                targets,
                next_index,
                deadline,
            } => {
                if now >= *deadline {
                    if *next_index < targets.len() {
                        let targets = targets.clone();
                        let next_index = *next_index;
                        let target = targets[next_index];
                        self.state = WarmupState::FallbackProbe {
                            targets,
                            next_index,
                            next_attempt_at: now,
                            retries_left: 2,
                        };
                        Some(WarmupAction::SeekAndStep(target))
                    } else {
                        self.state = WarmupState::Exhausted;
                        None
                    }
                } else {
                    None
                }
            }
            WarmupState::Primed | WarmupState::Exhausted => None,
        }
    }

    fn record_action_result(
        &mut self,
        now: std::time::Instant,
        action: WarmupAction,
        succeeded: bool,
    ) {
        match (&mut self.state, action) {
            (WarmupState::Primed, _) | (WarmupState::Exhausted, _) => {}
            (
                WarmupState::WaitingOriginNatural { duration, .. },
                WarmupAction::FrameStepAtOrigin,
            ) => {
                let duration = *duration;
                if succeeded {
                    self.state = WarmupState::WaitingOriginStep {
                        deadline: now + Duration::from_millis(150),
                        duration,
                    };
                } else {
                    self.state = WarmupState::OriginStepRetryWait {
                        retry_at: now + Duration::from_millis(100),
                        retries_left: 2,
                        duration,
                    };
                }
            }
            (
                WarmupState::OriginStepRetryWait {
                    retry_at,
                    retries_left,
                    duration,
                },
                WarmupAction::FrameStepAtOrigin,
            ) => {
                let duration = *duration;
                if succeeded {
                    self.state = WarmupState::WaitingOriginStep {
                        deadline: now + Duration::from_millis(150),
                        duration,
                    };
                } else if *retries_left > 0 {
                    *retries_left -= 1;
                    *retry_at = now + Duration::from_millis(100);
                } else {
                    let targets = fallback_probe_targets(duration);
                    if targets.is_empty() {
                        self.state = WarmupState::Exhausted;
                    } else {
                        self.state = WarmupState::FallbackProbe {
                            targets,
                            next_index: 0,
                            next_attempt_at: now,
                            retries_left: 2,
                        };
                    }
                }
            }
            (
                WarmupState::FallbackProbe {
                    targets,
                    next_index,
                    next_attempt_at,
                    retries_left,
                },
                WarmupAction::SeekAndStep(_),
            ) => {
                if succeeded {
                    let targets = std::mem::take(targets);
                    let next_index = *next_index + 1;
                    self.state = WarmupState::WaitingFallbackFrame {
                        targets,
                        next_index,
                        deadline: now + Duration::from_millis(150),
                    };
                } else if *retries_left > 0 {
                    *retries_left -= 1;
                    *next_attempt_at = now + Duration::from_millis(100);
                } else if *next_index + 1 < targets.len() {
                    *next_index += 1;
                    *next_attempt_at = now;
                    *retries_left = 2;
                } else {
                    self.state = WarmupState::Exhausted;
                }
            }
            _ => {}
        }
    }
}

#[cfg(all(test, windows))]
mod warmup_tests {
    use super::{StartupWarmup, WarmupAction, WarmupState, fallback_probe_targets};
    use std::time::{Duration, Instant};

    #[test]
    fn origin_frame_at_zero_skips_seek_and_frame_step() {
        let mut warmup = StartupWarmup::new();
        let t0 = Instant::now();
        assert_eq!(warmup.poll(t0, Some(10.0)), None);
        warmup.mark_frame_produced();
        assert_eq!(warmup.state, WarmupState::Primed);
        assert_eq!(warmup.poll(t0 + Duration::from_secs(1), Some(10.0)), None);
    }

    #[test]
    fn origin_frame_step_preserves_zero_to_one_second_captions() {
        let mut warmup = StartupWarmup::new();
        let t0 = Instant::now();
        assert_eq!(warmup.poll(t0, Some(10.0)), None);
        let t1 = t0 + Duration::from_millis(100);
        let action = warmup.poll(t1, Some(10.0));
        assert_eq!(action, Some(WarmupAction::FrameStepAtOrigin));
        warmup.record_action_result(t1, WarmupAction::FrameStepAtOrigin, true);
        warmup.mark_frame_produced();
        assert_eq!(warmup.state, WarmupState::Primed);
        assert_eq!(warmup.poll(t1 + Duration::from_secs(1), Some(10.0)), None);
    }

    #[test]
    fn fallback_probes_clamp_strictly_below_sub_second_duration() {
        assert_eq!(fallback_probe_targets(0.6), vec![0.1, 0.25, 0.5]);
        assert_eq!(fallback_probe_targets(0.2), vec![0.1]);
        let very_short = fallback_probe_targets(0.08);
        assert_eq!(very_short.len(), 2);
        assert!(very_short.iter().all(|&t| t > 0.0 && t < 0.08));
        assert!(fallback_probe_targets(0.0).is_empty());
        assert!(fallback_probe_targets(f64::NAN).is_empty());
    }

    #[test]
    fn fallback_stops_at_first_probe_that_renders_frame() {
        let mut warmup = StartupWarmup::new();
        let t0 = Instant::now();
        assert_eq!(warmup.poll(t0, Some(10.0)), None);

        let t1 = t0 + Duration::from_millis(100);
        assert_eq!(
            warmup.poll(t1, Some(10.0)),
            Some(WarmupAction::FrameStepAtOrigin)
        );
        warmup.record_action_result(t1, WarmupAction::FrameStepAtOrigin, true);

        let t2 = t1 + Duration::from_millis(150);
        let first_probe = warmup.poll(t2, Some(10.0));
        assert_eq!(first_probe, Some(WarmupAction::SeekAndStep(0.1)));
        warmup.record_action_result(t2, WarmupAction::SeekAndStep(0.1), true);
        warmup.mark_frame_produced();
        assert_eq!(warmup.state, WarmupState::Primed);
        assert_eq!(warmup.poll(t2 + Duration::from_secs(1), Some(10.0)), None);
    }

    #[test]
    fn origin_frame_step_error_retries_before_fallback() {
        let mut warmup = StartupWarmup::new();
        let t0 = Instant::now();
        assert_eq!(warmup.poll(t0, Some(0.5)), None);

        let t1 = t0 + Duration::from_millis(100);
        assert_eq!(
            warmup.poll(t1, Some(0.5)),
            Some(WarmupAction::FrameStepAtOrigin)
        );
        warmup.record_action_result(t1, WarmupAction::FrameStepAtOrigin, false);
        assert_eq!(warmup.poll(t1 + Duration::from_millis(50), Some(0.5)), None);

        let t2 = t1 + Duration::from_millis(100);
        assert_eq!(
            warmup.poll(t2, Some(0.5)),
            Some(WarmupAction::FrameStepAtOrigin)
        );
        warmup.record_action_result(t2, WarmupAction::FrameStepAtOrigin, true);

        let t3 = t2 + Duration::from_millis(150);
        assert_eq!(
            warmup.poll(t3, Some(0.5)),
            Some(WarmupAction::SeekAndStep(0.1))
        );
    }
}
