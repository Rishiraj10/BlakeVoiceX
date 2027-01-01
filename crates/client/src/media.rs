//! Real LiveKit Cloud native media engine for BlakeVoiceX.
//!
//! * When compiled with `--features livekit-media` on Windows MSVC, connects directly to the
//!   LiveKit Cloud room using the Worker-issued JWT token, streams microphone audio via `cpal`
//!   with WebRTC AEC/NS/AGC, mixes and plays remote participants' audio through the selected
//!   Windows output device, captures webcam video via `nokhwa` (Media Foundation), captures
//!   monitors/windows via `xcap` at 480p/720p and 15/30 fps, and delivers decoded RGBA frames to
//!   the Slint UI.
//! * When compiled without `livekit-media` (e.g. local `w64devkit` GNU builds), compiles to a
//!   clean inert stub so chat/friends/devices still build fast without `libwebrtc`.

use blakevoicex_client_core::VoiceCredentials;

/// True when this binary contains the real LiveKit native media engine.
pub const MEDIA_ENGINE_LIVE: bool = cfg!(all(windows, feature = "livekit-media"));

/// Current media preferences synced from the Slint UI.
#[derive(Clone, Debug)]
pub struct MediaSettings {
    pub muted: bool,
    pub deafened: bool,
    pub ptt_active: bool,
    pub noise_cancel: bool,
    pub camera_on: bool,
    pub screen_sharing: bool,
    pub share_target: String,
    pub share_res: String,
    pub share_fps: u32,
    pub mic_device_name: String,
    pub out_device_name: String,
    pub cam_device_idx: usize,
    pub input_volume: u8,
    pub output_volume: u8,
}

impl Default for MediaSettings {
    fn default() -> Self {
        Self {
            muted: false,
            deafened: false,
            ptt_active: false,
            noise_cancel: true,
            camera_on: false,
            screen_sharing: false,
            share_target: "Display 1".to_owned(),
            share_res: "720p".to_owned(),
            share_fps: 15,
            mic_device_name: String::new(),
            out_device_name: String::new(),
            cam_device_idx: 0,
            input_volume: 100,
            output_volume: 50,
        }
    }
}

/// Which video slot a pushed RGBA frame belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VideoSlot {
    /// Primary stage (remote screen share preferred, else remote camera).
    RemoteStage,
    /// Small self-preview for the local webcam.
    LocalPreview,
}

/// UI callbacks fired from background media threads.
#[derive(Clone)]
pub struct MediaCallbacks {
    pub on_status: std::sync::Arc<dyn Fn(String) + Send + Sync>,
    pub on_mic_level: std::sync::Arc<dyn Fn(u8) + Send + Sync>,
    pub on_video_frame: std::sync::Arc<dyn Fn(VideoSlot, String, u32, u32, Vec<u8>) + Send + Sync>,
    pub on_video_cleared: std::sync::Arc<dyn Fn(VideoSlot) + Send + Sync>,
}

// =============================================================================================
// Stub implementation (used when `livekit-media` is not enabled, e.g. w64devkit GNU builds)
// =============================================================================================

#[cfg(not(all(windows, feature = "livekit-media")))]
pub struct MediaController;

#[cfg(not(all(windows, feature = "livekit-media")))]
impl MediaController {
    pub fn start(
        _creds_rx: tokio::sync::watch::Receiver<Option<VoiceCredentials>>,
        _callbacks: MediaCallbacks,
    ) -> Self {
        Self
    }

    pub fn update_settings(&self, _mutate: impl FnOnce(&mut MediaSettings)) {}

    pub fn set_mic_test(&self, _active: bool, _mic_device_name: String) {}
}

// =============================================================================================
// Real LiveKit + cpal + xcap + nokhwa implementation (Windows MSVC + `--features livekit-media`)
// =============================================================================================

#[cfg(all(windows, feature = "livekit-media"))]
pub struct MediaController {
    settings: std::sync::Arc<std::sync::Mutex<MediaSettings>>,
    settings_notify: std::sync::Arc<tokio::sync::Notify>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    test_stop: std::sync::Mutex<Option<std::sync::Arc<std::sync::atomic::AtomicBool>>>,
    callbacks: MediaCallbacks,
}

#[cfg(all(windows, feature = "livekit-media"))]
impl MediaController {
    pub fn start(
        creds_rx: tokio::sync::watch::Receiver<Option<VoiceCredentials>>,
        callbacks: MediaCallbacks,
    ) -> Self {
        use std::sync::atomic::AtomicBool;
        use std::sync::{Arc, Mutex};

        let settings = Arc::new(Mutex::new(MediaSettings::default()));
        let settings_notify = Arc::new(tokio::sync::Notify::new());
        let stop = Arc::new(AtomicBool::new(false));

        let s_clone = Arc::clone(&settings);
        let n_clone = Arc::clone(&settings_notify);
        let stop_clone = Arc::clone(&stop);
        let cb_clone = callbacks.clone();

        let _ = std::thread::Builder::new()
            .name("bvx-livekit".to_owned())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .thread_name("bvx-lk-rt")
                    .build()
                {
                    Ok(rt) => rt,
                    Err(err) => {
                        (cb_clone.on_status)(format!("Could not start LiveKit runtime: {err}"));
                        return;
                    }
                };
                rt.block_on(engine_loop(
                    creds_rx, s_clone, n_clone, stop_clone, cb_clone,
                ));
            });

        Self {
            settings,
            settings_notify,
            stop,
            test_stop: Mutex::new(None),
            callbacks,
        }
    }

    pub fn update_settings(&self, mutate: impl FnOnce(&mut MediaSettings)) {
        if let Ok(mut guard) = self.settings.lock() {
            mutate(&mut guard);
        }
        self.settings_notify.notify_waiters();
    }

    pub fn set_mic_test(&self, active: bool, mic_device_name: String) {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;

        if let Ok(mut slot) = self.test_stop.lock() {
            if let Some(prev) = slot.take() {
                prev.store(true, Ordering::Relaxed);
            }
            if !active {
                (self.callbacks.on_mic_level)(0);
                return;
            }
            let flag = Arc::new(AtomicBool::new(false));
            *slot = Some(Arc::clone(&flag));
            let settings = Arc::clone(&self.settings);
            let on_level = Arc::clone(&self.callbacks.on_mic_level);
            let on_status = Arc::clone(&self.callbacks.on_status);
            let _ = std::thread::Builder::new()
                .name("bvx-mic-test".to_owned())
                .spawn(move || {
                    run_mic_test_capture(mic_device_name, flag, settings, on_level, on_status);
                });
        }
    }
}

#[cfg(all(windows, feature = "livekit-media"))]
impl Drop for MediaController {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Ok(mut slot) = self.test_stop.lock() {
            if let Some(prev) = slot.take() {
                prev.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }
        self.settings_notify.notify_waiters();
    }
}

#[cfg(all(windows, feature = "livekit-media"))]
async fn engine_loop(
    mut creds_rx: tokio::sync::watch::Receiver<Option<VoiceCredentials>>,
    settings: std::sync::Arc<std::sync::Mutex<MediaSettings>>,
    settings_notify: std::sync::Arc<tokio::sync::Notify>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    callbacks: MediaCallbacks,
) {
    use std::sync::atomic::Ordering;

    let mut active_session: Option<ActiveRoomSession> = None;

    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let creds = creds_rx.borrow_and_update().clone();

        if let Some(old) = active_session.take() {
            old.shutdown().await;
            (callbacks.on_video_cleared)(VideoSlot::RemoteStage);
            (callbacks.on_video_cleared)(VideoSlot::LocalPreview);
        }

        if let Some(creds) = creds {
            (callbacks.on_status)("Connecting LiveKit audio/video…".to_owned());
            match ActiveRoomSession::connect(
                creds,
                std::sync::Arc::clone(&settings),
                std::sync::Arc::clone(&settings_notify),
                callbacks.clone(),
            )
            .await
            {
                Ok(session) => {
                    (callbacks.on_status)("LiveKit connected — mic & speakers active".to_owned());
                    active_session = Some(session);
                }
                Err(err) => {
                    tracing::error!(error = %err, "LiveKit room connect failed");
                    (callbacks.on_status)(format!("LiveKit connection error: {err}"));
                }
            }
        } else {
            (callbacks.on_status)(String::new());
        }

        if creds_rx.changed().await.is_err() {
            break;
        }
    }

    if let Some(session) = active_session.take() {
        session.shutdown().await;
    }
}

#[cfg(all(windows, feature = "livekit-media"))]
struct ActiveRoomSession {
    room: std::sync::Arc<livekit::Room>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

#[cfg(all(windows, feature = "livekit-media"))]
impl ActiveRoomSession {
    async fn connect(
        creds: VoiceCredentials,
        settings: std::sync::Arc<std::sync::Mutex<MediaSettings>>,
        settings_notify: std::sync::Arc<tokio::sync::Notify>,
        callbacks: MediaCallbacks,
    ) -> Result<Self, String> {
        use futures_util::StreamExt;
        use livekit::options::TrackPublishOptions;
        use livekit::prelude::*;
        use livekit::track::TrackSource;
        use livekit::webrtc::audio_frame::AudioFrame;
        use livekit::webrtc::audio_source::native::NativeAudioSource;
        use livekit::webrtc::audio_source::{AudioSourceOptions, RtcAudioSource};
        use livekit::webrtc::audio_stream::native::NativeAudioStream;
        use livekit::webrtc::video_source::native::NativeVideoSource;
        use livekit::webrtc::video_source::{RtcVideoSource, VideoResolution};
        use livekit::webrtc::video_stream::native::NativeVideoStream;
        use std::borrow::Cow;
        use std::collections::{HashMap, VecDeque};
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, Mutex};
        use std::time::{Duration, Instant};

        let mut options = RoomOptions::default();
        options.auto_subscribe = true;
        let (room, mut room_events) = Room::connect(&creds.url, &creds.token, options)
            .await
            .map_err(|e| e.to_string())?;
        let room = Arc::new(room);
        let stop = Arc::new(AtomicBool::new(false));
        let mut tasks = Vec::new();

        // Snapshot initial settings for audio processing flags.
        let initial_settings = settings.lock().map(|g| g.clone()).unwrap_or_default();

        // 1. Microphone source -> publish to LiveKit
        let audio_source = NativeAudioSource::new(
            AudioSourceOptions {
                echo_cancellation: initial_settings.noise_cancel,
                noise_suppression: initial_settings.noise_cancel,
                auto_gain_control: true,
            },
            48_000,
            1,
            200,
        );
        let mic_track = LocalAudioTrack::create_audio_track(
            "microphone",
            RtcAudioSource::Native(audio_source.clone()),
        );
        if let Err(err) = room
            .local_participant()
            .publish_track(
                LocalTrack::Audio(mic_track),
                TrackPublishOptions {
                    source: TrackSource::Microphone,
                    dtx: true,
                    red: true,
                    ..Default::default()
                },
            )
            .await
        {
            (callbacks.on_status)(format!("Mic publish warning: {err}"));
        }

        // Bounded queue from cpal input callback thread -> async LiveKit capture loop.
        let (mic_tx, mut mic_rx) = tokio::sync::mpsc::channel::<Vec<i16>>(64);
        let mic_stop = Arc::clone(&stop);
        let mic_settings = Arc::clone(&settings);
        let mic_status = Arc::clone(&callbacks.on_status);
        let mic_level_cb = Arc::clone(&callbacks.on_mic_level);
        std::thread::Builder::new()
            .name("bvx-mic-cap".to_owned())
            .spawn(move || {
                run_mic_capture(mic_tx, mic_stop, mic_settings, mic_status, mic_level_cb);
            })
            .ok();

        let cap_source = audio_source.clone();
        let cap_stop = Arc::clone(&stop);
        tasks.push(tokio::spawn(async move {
            while let Some(samples) = mic_rx.recv().await {
                if cap_stop.load(Ordering::Relaxed) {
                    break;
                }
                let frame = AudioFrame {
                    data: Cow::Borrowed(&samples),
                    sample_rate: 48_000,
                    num_channels: 1,
                    samples_per_channel: samples.len() as u32,
                };
                if let Err(err) = cap_source.capture_frame(&frame).await {
                    tracing::debug!(error = %err, "capture_frame failed");
                }
            }
        }));

        // 2. Shared speaker mixer -> cpal output thread
        let mixer: Arc<Mutex<HashMap<String, VecDeque<i16>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let out_mixer = Arc::clone(&mixer);
        let out_stop = Arc::clone(&stop);
        let out_settings = Arc::clone(&settings);
        let out_status = Arc::clone(&callbacks.on_status);
        std::thread::Builder::new()
            .name("bvx-spk-out".to_owned())
            .spawn(move || {
                run_speaker_output(out_mixer, out_stop, out_settings, out_status);
            })
            .ok();

        // 3. Camera & screen share controller task (publishes/unpublishes tracks on demand)
        let media_room = Arc::clone(&room);
        let media_stop = Arc::clone(&stop);
        let media_settings = Arc::clone(&settings);
        let media_notify = Arc::clone(&settings_notify);
        let media_cb = callbacks.clone();
        tasks.push(tokio::spawn(async move {
            let mut cam_pub_sid: Option<TrackSid> = None;
            let mut cam_stop: Option<Arc<AtomicBool>> = None;
            let mut share_pub_sid: Option<TrackSid> = None;
            let mut share_stop: Option<Arc<AtomicBool>> = None;
            let mut active_cam_idx: usize = usize::MAX;
            let mut active_share_key: String = String::new();

            loop {
                if media_stop.load(Ordering::Relaxed) {
                    break;
                }
                let cur = media_settings.lock().map(|g| g.clone()).unwrap_or_default();

                // --- Camera toggle / device switch ---
                if !cur.camera_on || cur.cam_device_idx != active_cam_idx {
                    if let Some(flag) = cam_stop.take() {
                        flag.store(true, Ordering::Relaxed);
                    }
                    if let Some(sid) = cam_pub_sid.take() {
                        let _ = media_room.local_participant().unpublish_track(&sid).await;
                    }
                    if !cur.camera_on {
                        active_cam_idx = usize::MAX;
                        (media_cb.on_video_cleared)(VideoSlot::LocalPreview);
                    }
                }
                if cur.camera_on && cam_pub_sid.is_none() {
                    let source = NativeVideoSource::new(
                        VideoResolution {
                            width: 640,
                            height: 360,
                        },
                        false,
                    );
                    let track = LocalVideoTrack::create_video_track(
                        "camera",
                        RtcVideoSource::Native(source.clone()),
                    );
                    match media_room
                        .local_participant()
                        .publish_track(
                            LocalTrack::Video(track),
                            TrackPublishOptions {
                                source: TrackSource::Camera,
                                ..Default::default()
                            },
                        )
                        .await
                    {
                        Ok(pub_handle) => {
                            let flag = Arc::new(AtomicBool::new(false));
                            cam_stop = Some(Arc::clone(&flag));
                            cam_pub_sid = Some(pub_handle.sid());
                            active_cam_idx = cur.cam_device_idx;
                            let cb_clone = media_cb.clone();
                            let cam_idx = cur.cam_device_idx;
                            std::thread::Builder::new()
                                .name("bvx-cam-cap".to_owned())
                                .spawn(move || {
                                    run_camera_capture(cam_idx, source, flag, cb_clone);
                                })
                                .ok();
                        }
                        Err(err) => {
                            (media_cb.on_status)(format!("Could not start camera: {err}"));
                        }
                    }
                }

                // --- Screen share toggle / target / quality switch ---
                let share_key = format!("{}|{}|{}", cur.share_target, cur.share_res, cur.share_fps);
                if !cur.screen_sharing || share_key != active_share_key {
                    if let Some(flag) = share_stop.take() {
                        flag.store(true, Ordering::Relaxed);
                    }
                    if let Some(sid) = share_pub_sid.take() {
                        let _ = media_room.local_participant().unpublish_track(&sid).await;
                    }
                    if !cur.screen_sharing {
                        active_share_key.clear();
                    }
                }
                if cur.screen_sharing && share_pub_sid.is_none() {
                    let (max_w, max_h) = if cur.share_res == "480p" {
                        (854u32, 480u32)
                    } else {
                        (1280u32, 720u32)
                    };
                    let fps = cur.share_fps.clamp(15, 30);
                    let source = NativeVideoSource::new(
                        VideoResolution {
                            width: max_w,
                            height: max_h,
                        },
                        true,
                    );
                    let track = LocalVideoTrack::create_video_track(
                        "screenshare",
                        RtcVideoSource::Native(source.clone()),
                    );
                    match media_room
                        .local_participant()
                        .publish_track(
                            LocalTrack::Video(track),
                            TrackPublishOptions {
                                source: TrackSource::Screenshare,
                                ..Default::default()
                            },
                        )
                        .await
                    {
                        Ok(pub_handle) => {
                            let flag = Arc::new(AtomicBool::new(false));
                            share_stop = Some(Arc::clone(&flag));
                            share_pub_sid = Some(pub_handle.sid());
                            active_share_key = share_key;
                            let target = cur.share_target.clone();
                            let status_cb = Arc::clone(&media_cb.on_status);
                            std::thread::Builder::new()
                                .name("bvx-scr-cap".to_owned())
                                .spawn(move || {
                                    run_screen_capture(
                                        target, max_w, max_h, fps, source, flag, status_cb,
                                    );
                                })
                                .ok();
                        }
                        Err(err) => {
                            (media_cb.on_status)(format!("Could not start screen share: {err}"));
                        }
                    }
                }

                tokio::select! {
                    _ = media_notify.notified() => {}
                    _ = tokio::time::sleep(Duration::from_millis(500)) => {}
                }
            }

            if let Some(flag) = cam_stop.take() {
                flag.store(true, Ordering::Relaxed);
            }
            if let Some(flag) = share_stop.take() {
                flag.store(true, Ordering::Relaxed);
            }
            if let Some(sid) = cam_pub_sid.take() {
                let _ = media_room.local_participant().unpublish_track(&sid).await;
            }
            if let Some(sid) = share_pub_sid.take() {
                let _ = media_room.local_participant().unpublish_track(&sid).await;
            }
        }));

        // 4. Room event listener -> remote audio playback + remote video rendering
        let ev_stop = Arc::clone(&stop);
        let ev_mixer = Arc::clone(&mixer);
        let ev_cb = callbacks.clone();
        tasks.push(tokio::spawn(async move {
            let mut active_video_sid: Option<String> = None;
            let mut active_video_is_screen = false;

            while let Some(event) = room_events.recv().await {
                if ev_stop.load(Ordering::Relaxed) {
                    break;
                }
                match event {
                    RoomEvent::TrackSubscribed {
                        track,
                        publication,
                        participant,
                    } => match track {
                        RemoteTrack::Audio(audio_track) => {
                            let track_key = publication.sid().to_string();
                            let mixer_ref = Arc::clone(&ev_mixer);
                            let task_stop = Arc::clone(&ev_stop);
                            let mut stream =
                                NativeAudioStream::new(audio_track.rtc_track(), 48_000, 1);
                            tokio::spawn(async move {
                                while let Some(frame) = stream.next().await {
                                    if task_stop.load(Ordering::Relaxed) {
                                        break;
                                    }
                                    if let Ok(mut map) = mixer_ref.lock() {
                                        let q = map.entry(track_key.clone()).or_default();
                                        for &sample in frame.data.iter() {
                                            q.push_back(sample);
                                        }
                                        // Cap jitter buffer (~200 ms @ 48 kHz) so latency stays low.
                                        while q.len() > 9_600 {
                                            q.pop_front();
                                        }
                                    }
                                }
                                if let Ok(mut map) = mixer_ref.lock() {
                                    map.remove(&track_key);
                                }
                            });
                        }
                        RemoteTrack::Video(video_track) => {
                            let is_screen = publication.source() == TrackSource::Screenshare;
                            let sid = publication.sid().to_string();
                            if active_video_sid.is_some() && active_video_is_screen && !is_screen {
                                continue;
                            }
                            active_video_sid = Some(sid.clone());
                            active_video_is_screen = is_screen;
                            let label = if is_screen {
                                format!("{}'s screen", participant.identity())
                            } else {
                                format!("{}'s camera", participant.identity())
                            };
                            let cb_clone = ev_cb.clone();
                            let task_stop = Arc::clone(&ev_stop);
                            let mut stream = NativeVideoStream::new(video_track.rtc_track());
                            let sid_check = sid.clone();
                            tokio::spawn(async move {
                                let mut last_push = Instant::now() - Duration::from_secs(1);
                                while let Some(video_frame) = stream.next().await {
                                    if task_stop.load(Ordering::Relaxed) {
                                        break;
                                    }
                                    // Throttle UI redraws to ~15 fps so Slint software renderer stays snappy.
                                    if last_push.elapsed() < Duration::from_millis(66) {
                                        continue;
                                    }
                                    last_push = Instant::now();
                                    let i420 = video_frame.buffer.to_i420();
                                    let (w, h, rgba) = i420_to_rgba_scaled(&i420, 960, 540);
                                    if w > 0 && h > 0 {
                                        (cb_clone.on_video_frame)(
                                            VideoSlot::RemoteStage,
                                            label.clone(),
                                            w,
                                            h,
                                            rgba,
                                        );
                                    }
                                }
                                tracing::debug!(sid = %sid_check, "remote video stream ended");
                            });
                        }
                    },
                    RoomEvent::TrackUnsubscribed { publication, .. } => {
                        let sid = publication.sid().to_string();
                        if let Ok(mut map) = ev_mixer.lock() {
                            map.remove(&sid);
                        }
                        if active_video_sid.as_deref() == Some(sid.as_str()) {
                            active_video_sid = None;
                            active_video_is_screen = false;
                            (ev_cb.on_video_cleared)(VideoSlot::RemoteStage);
                        }
                    }
                    RoomEvent::Disconnected { reason } => {
                        (ev_cb.on_status)(format!("LiveKit disconnected: {reason:?}"));
                        (ev_cb.on_video_cleared)(VideoSlot::RemoteStage);
                        break;
                    }
                    _ => {}
                }
            }
        }));

        Ok(Self { room, stop, tasks })
    }

    async fn shutdown(self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        let _ = self.room.close().await;
        for task in self.tasks {
            task.abort();
        }
    }
}

#[cfg(all(windows, feature = "livekit-media"))]
fn run_mic_capture(
    tx: tokio::sync::mpsc::Sender<Vec<i16>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    settings: std::sync::Arc<std::sync::Mutex<MediaSettings>>,
    on_status: std::sync::Arc<dyn Fn(String) + Send + Sync>,
    on_mic_level: std::sync::Arc<dyn Fn(u8) + Send + Sync>,
) {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::SampleFormat;
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    let host = cpal::default_host();
    let desired = settings
        .lock()
        .map(|g| g.mic_device_name.clone())
        .unwrap_or_default();
    let device = pick_input_device(&host, &desired);
    let Some(device) = device else {
        on_status("No microphone device found.".to_owned());
        on_mic_level(0);
        return;
    };
    let supported = match device.default_input_config() {
        Ok(cfg) => cfg,
        Err(err) => {
            on_status(format!("Microphone config error: {err}"));
            on_mic_level(0);
            return;
        }
    };
    let in_rate = supported.sample_rate().0 as f32;
    let in_ch = supported.channels() as usize;
    let fmt = supported.sample_format();
    let stream_cfg: cpal::StreamConfig = supported.into();

    let mut phase: f32 = 0.0;
    let mut chunk: Vec<i16> = Vec::with_capacity(480);
    let mut level_acc: f64 = 0.0;
    let mut level_count: u32 = 0;
    let step = in_rate / 48_000.0;
    let level_cb = std::sync::Arc::clone(&on_mic_level);

    let mut push_mono = move |mono: &[f32]| {
        let cur = settings.lock().map(|g| g.clone()).unwrap_or_default();
        let muted = cur.muted || cur.deafened;
        let gain = (cur.input_volume as f32 / 100.0).clamp(0.0, 1.5);
        while (phase as usize) < mono.len() {
            let idx = phase as usize;
            let f_sample = if muted {
                0.0
            } else {
                (mono[idx] * gain).clamp(-1.0, 1.0)
            };
            level_acc += f64::from(f_sample * f_sample);
            level_count += 1;
            if level_count >= 2_880 {
                let rms = (level_acc / f64::from(level_count)).sqrt() as f32;
                let meter = if muted {
                    0
                } else {
                    (rms * 280.0).clamp(0.0, 100.0) as u8
                };
                level_cb(meter);
                level_acc = 0.0;
                level_count = 0;
            }
            let sample = (f_sample * i16::MAX as f32) as i16;
            chunk.push(sample);
            if chunk.len() == 480 {
                let out = std::mem::replace(&mut chunk, Vec::with_capacity(480));
                let _ = tx.try_send(out);
            }
            phase += step;
        }
        phase -= mono.len() as f32;
        if phase < 0.0 {
            phase = 0.0;
        }
    };

    let err_status = std::sync::Arc::clone(&on_status);
    let err_fn = move |err| {
        tracing::warn!(error = %err, "microphone stream error");
        err_status(format!("Mic error: {err}"));
    };

    let stream = match fmt {
        SampleFormat::F32 => device.build_input_stream(
            &stream_cfg,
            move |data: &[f32], _| {
                let frames = data.len() / in_ch.max(1);
                let mut mono = Vec::with_capacity(frames);
                for f in 0..frames {
                    let mut sum = 0.0f32;
                    for c in 0..in_ch.max(1) {
                        sum += data[f * in_ch.max(1) + c];
                    }
                    mono.push(sum / in_ch.max(1) as f32);
                }
                push_mono(&mono);
            },
            err_fn,
            None,
        ),
        SampleFormat::I16 => device.build_input_stream(
            &stream_cfg,
            move |data: &[i16], _| {
                let frames = data.len() / in_ch.max(1);
                let mut mono = Vec::with_capacity(frames);
                for f in 0..frames {
                    let mut sum = 0.0f32;
                    for c in 0..in_ch.max(1) {
                        sum += data[f * in_ch.max(1) + c] as f32 / i16::MAX as f32;
                    }
                    mono.push(sum / in_ch.max(1) as f32);
                }
                push_mono(&mono);
            },
            err_fn,
            None,
        ),
        SampleFormat::U16 => device.build_input_stream(
            &stream_cfg,
            move |data: &[u16], _| {
                let frames = data.len() / in_ch.max(1);
                let mut mono = Vec::with_capacity(frames);
                for f in 0..frames {
                    let mut sum = 0.0f32;
                    for c in 0..in_ch.max(1) {
                        sum += (data[f * in_ch.max(1) + c] as f32 / 32768.0) - 1.0;
                    }
                    mono.push(sum / in_ch.max(1) as f32);
                }
                push_mono(&mono);
            },
            err_fn,
            None,
        ),
        _ => {
            on_status("Unsupported microphone sample format.".to_owned());
            return;
        }
    };

    let Ok(stream) = stream else {
        on_status("Could not open microphone stream.".to_owned());
        return;
    };
    if let Err(err) = stream.play() {
        on_status(format!("Could not start microphone: {err}"));
        return;
    }

    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(100));
    }
    on_mic_level(0);
}

#[cfg(all(windows, feature = "livekit-media"))]
fn run_mic_test_capture(
    desired: String,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    settings: std::sync::Arc<std::sync::Mutex<MediaSettings>>,
    on_mic_level: std::sync::Arc<dyn Fn(u8) + Send + Sync>,
    on_status: std::sync::Arc<dyn Fn(String) + Send + Sync>,
) {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::SampleFormat;
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    let host = cpal::default_host();
    let Some(device) = pick_input_device(&host, &desired) else {
        on_status("No microphone device found.".to_owned());
        on_mic_level(0);
        return;
    };
    let supported = match device.default_input_config() {
        Ok(cfg) => cfg,
        Err(err) => {
            on_status(format!("Microphone config error: {err}"));
            on_mic_level(0);
            return;
        }
    };
    let in_rate = supported.sample_rate().0 as usize;
    let in_ch = supported.channels() as usize;
    let fmt = supported.sample_format();
    let stream_cfg: cpal::StreamConfig = supported.into();
    let window_samples = (in_rate / 16).max(256) as u32;

    let mut level_acc: f64 = 0.0;
    let mut level_count: u32 = 0;
    let level_cb = std::sync::Arc::clone(&on_mic_level);
    let mut feed = move |mono: &[f32]| {
        let gain = settings
            .lock()
            .map(|g| (g.input_volume as f32 / 100.0).clamp(0.0, 1.5))
            .unwrap_or(1.0);
        for &raw in mono {
            let s = (raw * gain).clamp(-1.0, 1.0);
            level_acc += f64::from(s * s);
            level_count += 1;
            if level_count >= window_samples {
                let rms = (level_acc / f64::from(level_count)).sqrt() as f32;
                let meter = (rms * 280.0).clamp(0.0, 100.0) as u8;
                level_cb(meter);
                level_acc = 0.0;
                level_count = 0;
            }
        }
    };

    let err_status = std::sync::Arc::clone(&on_status);
    let err_fn = move |err| {
        tracing::warn!(error = %err, "mic test stream error");
        err_status(format!("Mic test error: {err}"));
    };

    let stream = match fmt {
        SampleFormat::F32 => device.build_input_stream(
            &stream_cfg,
            move |data: &[f32], _| {
                let ch = in_ch.max(1);
                let frames = data.len() / ch;
                let mut mono = Vec::with_capacity(frames);
                for f in 0..frames {
                    let mut sum = 0.0f32;
                    for c in 0..ch {
                        sum += data[f * ch + c];
                    }
                    mono.push(sum / ch as f32);
                }
                feed(&mono);
            },
            err_fn,
            None,
        ),
        SampleFormat::I16 => device.build_input_stream(
            &stream_cfg,
            move |data: &[i16], _| {
                let ch = in_ch.max(1);
                let frames = data.len() / ch;
                let mut mono = Vec::with_capacity(frames);
                for f in 0..frames {
                    let mut sum = 0.0f32;
                    for c in 0..ch {
                        sum += data[f * ch + c] as f32 / i16::MAX as f32;
                    }
                    mono.push(sum / ch as f32);
                }
                feed(&mono);
            },
            err_fn,
            None,
        ),
        SampleFormat::U16 => device.build_input_stream(
            &stream_cfg,
            move |data: &[u16], _| {
                let ch = in_ch.max(1);
                let frames = data.len() / ch;
                let mut mono = Vec::with_capacity(frames);
                for f in 0..frames {
                    let mut sum = 0.0f32;
                    for c in 0..ch {
                        sum += (data[f * ch + c] as f32 / 32768.0) - 1.0;
                    }
                    mono.push(sum / ch as f32);
                }
                feed(&mono);
            },
            err_fn,
            None,
        ),
        _ => {
            on_mic_level(0);
            return;
        }
    };

    let Ok(stream) = stream else {
        on_mic_level(0);
        return;
    };
    if stream.play().is_err() {
        on_mic_level(0);
        return;
    }

    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(80));
    }
    on_mic_level(0);
}

#[cfg(all(windows, feature = "livekit-media"))]
fn run_speaker_output(
    mixer: std::sync::Arc<
        std::sync::Mutex<std::collections::HashMap<String, std::collections::VecDeque<i16>>>,
    >,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    settings: std::sync::Arc<std::sync::Mutex<MediaSettings>>,
    on_status: std::sync::Arc<dyn Fn(String) + Send + Sync>,
) {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::SampleFormat;
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    let host = cpal::default_host();
    let desired = settings
        .lock()
        .map(|g| g.out_device_name.clone())
        .unwrap_or_default();
    let Some(device) = pick_output_device(&host, &desired) else {
        on_status("No speaker device found.".to_owned());
        return;
    };
    let supported = match device.default_output_config() {
        Ok(cfg) => cfg,
        Err(err) => {
            on_status(format!("Speaker config error: {err}"));
            return;
        }
    };
    let out_rate = supported.sample_rate().0 as f32;
    let out_ch = supported.channels() as usize;
    let fmt = supported.sample_format();
    let stream_cfg: cpal::StreamConfig = supported.into();

    let mut phase: f32 = 0.0;
    let mut last_sample: f32 = 0.0;
    let step = 48_000.0 / out_rate;

    let mut next_sample = move || -> f32 {
        let cur = settings.lock().map(|g| g.clone()).unwrap_or_default();
        let gain = if cur.deafened {
            0.0
        } else {
            (cur.output_volume as f32 / 100.0).clamp(0.0, 1.5)
        };
        let whole = phase as usize;
        if whole >= 1 || last_sample == 0.0 {
            let pops = whole.max(1);
            let mut mixed = 0i32;
            if let Ok(mut map) = mixer.lock() {
                for _ in 0..pops {
                    mixed = 0;
                    for q in map.values_mut() {
                        if let Some(s) = q.pop_front() {
                            mixed = mixed.saturating_add(i32::from(s));
                        }
                    }
                }
            }
            last_sample = (mixed.clamp(i16::MIN as i32, i16::MAX as i32) as f32) / i16::MAX as f32;
            phase = (phase - whole as f32).max(0.0);
        }
        phase += step;
        (last_sample * gain).clamp(-1.0, 1.0)
    };

    let err_status = std::sync::Arc::clone(&on_status);
    let err_fn = move |err| {
        tracing::warn!(error = %err, "speaker stream error");
        err_status(format!("Speaker error: {err}"));
    };

    let stream = match fmt {
        SampleFormat::F32 => device.build_output_stream(
            &stream_cfg,
            move |data: &mut [f32], _| {
                let ch = out_ch.max(1);
                for frame in data.chunks_mut(ch) {
                    let s = next_sample();
                    for sample in frame.iter_mut() {
                        *sample = s;
                    }
                }
            },
            err_fn,
            None,
        ),
        SampleFormat::I16 => device.build_output_stream(
            &stream_cfg,
            move |data: &mut [i16], _| {
                let ch = out_ch.max(1);
                for frame in data.chunks_mut(ch) {
                    let s = (next_sample() * i16::MAX as f32) as i16;
                    for sample in frame.iter_mut() {
                        *sample = s;
                    }
                }
            },
            err_fn,
            None,
        ),
        _ => {
            on_status("Unsupported speaker sample format.".to_owned());
            return;
        }
    };

    let Ok(stream) = stream else {
        on_status("Could not open speaker stream.".to_owned());
        return;
    };
    if let Err(err) = stream.play() {
        on_status(format!("Could not start speakers: {err}"));
        return;
    }

    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(100));
    }
    on_mic_level(0);
}

#[cfg(all(windows, feature = "livekit-media"))]
fn run_mic_test_capture(
    desired: String,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    settings: std::sync::Arc<std::sync::Mutex<MediaSettings>>,
    on_mic_level: std::sync::Arc<dyn Fn(u8) + Send + Sync>,
    on_status: std::sync::Arc<dyn Fn(String) + Send + Sync>,
) {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use cpal::SampleFormat;
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    let host = cpal::default_host();
    let Some(device) = pick_input_device(&host, &desired) else {
        on_status("No microphone device found.".to_owned());
        on_mic_level(0);
        return;
    };
    let supported = match device.default_input_config() {
        Ok(cfg) => cfg,
        Err(err) => {
            on_status(format!("Microphone config error: {err}"));
            on_mic_level(0);
            return;
        }
    };
    let in_rate = supported.sample_rate().0 as usize;
    let in_ch = supported.channels() as usize;
    let fmt = supported.sample_format();
    let stream_cfg: cpal::StreamConfig = supported.into();
    let window_samples = (in_rate / 16).max(256) as u32;

    let mut level_acc: f64 = 0.0;
    let mut level_count: u32 = 0;
    let level_cb = std::sync::Arc::clone(&on_mic_level);
    let mut feed = move |mono: &[f32]| {
        let gain = settings
            .lock()
            .map(|g| (g.input_volume as f32 / 100.0).clamp(0.0, 1.5))
            .unwrap_or(1.0);
        for &raw in mono {
            let s = (raw * gain).clamp(-1.0, 1.0);
            level_acc += f64::from(s * s);
            level_count += 1;
            if level_count >= window_samples {
                let rms = (level_acc / f64::from(level_count)).sqrt() as f32;
                let meter = (rms * 280.0).clamp(0.0, 100.0) as u8;
                level_cb(meter);
                level_acc = 0.0;
                level_count = 0;
            }
        }
    };

    let err_status = std::sync::Arc::clone(&on_status);
    let err_fn = move |err| {
        tracing::warn!(error = %err, "mic test stream error");
        err_status(format!("Mic test error: {err}"));
    };

    let stream = match fmt {
        SampleFormat::F32 => device.build_input_stream(
            &stream_cfg,
            move |data: &[f32], _| {
                let ch = in_ch.max(1);
                let frames = data.len() / ch;
                let mut mono = Vec::with_capacity(frames);
                for f in 0..frames {
                    let mut sum = 0.0f32;
                    for c in 0..ch {
                        sum += data[f * ch + c];
                    }
                    mono.push(sum / ch as f32);
                }
                feed(&mono);
            },
            err_fn,
            None,
        ),
        SampleFormat::I16 => device.build_input_stream(
            &stream_cfg,
            move |data: &[i16], _| {
                let ch = in_ch.max(1);
                let frames = data.len() / ch;
                let mut mono = Vec::with_capacity(frames);
                for f in 0..frames {
                    let mut sum = 0.0f32;
                    for c in 0..ch {
                        sum += data[f * ch + c] as f32 / i16::MAX as f32;
                    }
                    mono.push(sum / ch as f32);
                }
                feed(&mono);
            },
            err_fn,
            None,
        ),
        SampleFormat::U16 => device.build_input_stream(
            &stream_cfg,
            move |data: &[u16], _| {
                let ch = in_ch.max(1);
                let frames = data.len() / ch;
                let mut mono = Vec::with_capacity(frames);
                for f in 0..frames {
                    let mut sum = 0.0f32;
                    for c in 0..ch {
                        sum += (data[f * ch + c] as f32 / 32768.0) - 1.0;
                    }
                    mono.push(sum / ch as f32);
                }
                feed(&mono);
            },
            err_fn,
            None,
        ),
        _ => {
            on_mic_level(0);
            return;
        }
    };

    let Ok(stream) = stream else {
        on_mic_level(0);
        return;
    };
    if stream.play().is_err() {
        on_mic_level(0);
        return;
    }

    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(80));
    }
    on_mic_level(0);
}

#[cfg(all(windows, feature = "livekit-media"))]
fn pick_input_device(host: &cpal::Host, desired: &str) -> Option<cpal::Device> {
    use cpal::traits::{DeviceTrait, HostTrait};
    let clean = desired.trim_end_matches(" (Default)").trim();
    if !clean.is_empty() {
        if let Ok(devs) = host.input_devices() {
            for d in devs {
                if d.name()
                    .map(|n| n.contains(clean) || clean.contains(&n))
                    .unwrap_or(false)
                {
                    return Some(d);
                }
            }
        }
    }
    host.default_input_device()
}

#[cfg(all(windows, feature = "livekit-media"))]
fn pick_output_device(host: &cpal::Host, desired: &str) -> Option<cpal::Device> {
    use cpal::traits::{DeviceTrait, HostTrait};
    let clean = desired.trim_end_matches(" (Default)").trim();
    if !clean.is_empty() {
        if let Ok(devs) = host.output_devices() {
            for d in devs {
                if d.name()
                    .map(|n| n.contains(clean) || clean.contains(&n))
                    .unwrap_or(false)
                {
                    return Some(d);
                }
            }
        }
    }
    host.default_output_device()
}

#[cfg(all(windows, feature = "livekit-media"))]
fn run_camera_capture(
    cam_idx: usize,
    source: livekit::webrtc::video_source::native::NativeVideoSource,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    callbacks: MediaCallbacks,
) {
    use livekit::webrtc::video_frame::{VideoFrame, VideoRotation};
    use nokhwa::pixel_format::RgbFormat;
    use nokhwa::utils::{CameraIndex, RequestedFormat, RequestedFormatType};
    use nokhwa::Camera;
    use std::sync::atomic::Ordering;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    let idx = CameraIndex::Index(cam_idx as u32);
    let requested =
        RequestedFormat::new::<RgbFormat>(RequestedFormatType::AbsoluteHighestFrameRate);
    let mut camera = match Camera::new(idx, requested) {
        Ok(cam) => cam,
        Err(err) => {
            (callbacks.on_status)(format!("Camera open error: {err}"));
            return;
        }
    };
    if let Err(err) = camera.open_stream() {
        (callbacks.on_status)(format!("Camera stream error: {err}"));
        return;
    }

    while !stop.load(Ordering::Relaxed) {
        match camera.frame() {
            Ok(frame) => {
                if let Ok(rgb) = frame.decode_image::<RgbFormat>() {
                    let src_w = rgb.width();
                    let src_h = rgb.height();
                    let (dst_w, dst_h, rgba) =
                        rgb_to_rgba_scaled(rgb.as_raw(), src_w, src_h, 640, 360);
                    let i420 = rgba_to_i420(&rgba, dst_w, dst_h);
                    let ts_us = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_micros() as i64)
                        .unwrap_or(0);
                    let vf = VideoFrame {
                        rotation: VideoRotation::VideoRotation0,
                        timestamp_us: ts_us,
                        frame_metadata: Default::default(),
                        buffer: i420,
                    };
                    source.capture_frame(&vf);
                    (callbacks.on_video_frame)(
                        VideoSlot::LocalPreview,
                        "You".to_owned(),
                        dst_w,
                        dst_h,
                        rgba,
                    );
                }
            }
            Err(_) => {
                std::thread::sleep(Duration::from_millis(33));
            }
        }
        std::thread::sleep(Duration::from_millis(33));
    }

    let _ = camera.stop_stream();
    (callbacks.on_video_cleared)(VideoSlot::LocalPreview);
}

#[cfg(all(windows, feature = "livekit-media"))]
fn run_screen_capture(
    target: String,
    max_w: u32,
    max_h: u32,
    fps: u32,
    source: livekit::webrtc::video_source::native::NativeVideoSource,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    on_status: std::sync::Arc<dyn Fn(String) + Send + Sync>,
) {
    use livekit::webrtc::video_frame::{VideoFrame, VideoRotation};
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    let interval = Duration::from_millis((1000 / fps.max(1)) as u64);

    let monitors = xcap::Monitor::all().unwrap_or_default();
    let windows = xcap::Window::all().unwrap_or_default();

    let chosen_monitor = if target == "Display 2" && monitors.len() > 1 {
        Some(&monitors[1])
    } else if target.starts_with("Display") {
        monitors.first()
    } else {
        None
    };

    let chosen_window = if chosen_monitor.is_none() {
        windows
            .iter()
            .find(|w| {
                !w.is_minimized().unwrap_or(false)
                    && w.title()
                        .map(|t| !t.is_empty() && t.to_lowercase().contains(&target.to_lowercase()))
                        .unwrap_or(false)
            })
            .or_else(|| windows.iter().find(|w| !w.is_minimized().unwrap_or(false)))
    } else {
        None
    };

    if chosen_monitor.is_none() && chosen_window.is_none() {
        on_status("No display or window available to share.".to_owned());
        return;
    }

    while !stop.load(Ordering::Relaxed) {
        let start = Instant::now();
        let captured = if let Some(m) = chosen_monitor {
            m.capture_image().ok()
        } else if let Some(w) = chosen_window {
            w.capture_image().ok()
        } else {
            None
        };
        if let Some(img) = captured {
            let (dst_w, dst_h, rgba) =
                rgba_to_rgba_scaled(img.as_raw(), img.width(), img.height(), max_w, max_h);
            let i420 = rgba_to_i420(&rgba, dst_w, dst_h);
            let ts_us = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_micros() as i64)
                .unwrap_or(0);
            let vf = VideoFrame {
                rotation: VideoRotation::VideoRotation0,
                timestamp_us: ts_us,
                frame_metadata: Default::default(),
                buffer: i420,
            };
            source.capture_frame(&vf);
        }
        let elapsed = start.elapsed();
        if elapsed < interval {
            std::thread::sleep(interval - elapsed);
        }
    }
}

#[cfg(all(windows, feature = "livekit-media"))]
fn fit_even(src_w: u32, src_h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    if src_w == 0 || src_h == 0 {
        return (0, 0);
    }
    let scale = (max_w as f32 / src_w as f32)
        .min(max_h as f32 / src_h as f32)
        .min(1.0);
    let w = (((src_w as f32 * scale) as u32).max(2)) & !1;
    let h = (((src_h as f32 * scale) as u32).max(2)) & !1;
    (w, h)
}

#[cfg(all(windows, feature = "livekit-media"))]
fn rgba_to_rgba_scaled(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    max_w: u32,
    max_h: u32,
) -> (u32, u32, Vec<u8>) {
    let (dst_w, dst_h) = fit_even(src_w, src_h, max_w, max_h);
    let mut dst = vec![0u8; (dst_w * dst_h * 4) as usize];
    for y in 0..dst_h {
        let sy = (y as u64 * src_h as u64 / dst_h as u64) as u32;
        for x in 0..dst_w {
            let sx = (x as u64 * src_w as u64 / dst_w as u64) as u32;
            let si = ((sy * src_w + sx) * 4) as usize;
            let di = ((y * dst_w + x) * 4) as usize;
            if si + 3 < src.len() {
                dst[di..di + 4].copy_from_slice(&src[si..si + 4]);
            }
        }
    }
    (dst_w, dst_h, dst)
}

#[cfg(all(windows, feature = "livekit-media"))]
fn rgb_to_rgba_scaled(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    max_w: u32,
    max_h: u32,
) -> (u32, u32, Vec<u8>) {
    let (dst_w, dst_h) = fit_even(src_w, src_h, max_w, max_h);
    let mut dst = vec![255u8; (dst_w * dst_h * 4) as usize];
    for y in 0..dst_h {
        let sy = (y as u64 * src_h as u64 / dst_h as u64) as u32;
        for x in 0..dst_w {
            let sx = (x as u64 * src_w as u64 / dst_w as u64) as u32;
            let si = ((sy * src_w + sx) * 3) as usize;
            let di = ((y * dst_w + x) * 4) as usize;
            if si + 2 < src.len() {
                dst[di] = src[si];
                dst[di + 1] = src[si + 1];
                dst[di + 2] = src[si + 2];
                dst[di + 3] = 255;
            }
        }
    }
    (dst_w, dst_h, dst)
}

#[cfg(all(windows, feature = "livekit-media"))]
fn rgba_to_i420(rgba: &[u8], width: u32, height: u32) -> livekit::webrtc::video_frame::I420Buffer {
    use livekit::webrtc::video_frame::I420Buffer;
    let mut buf = I420Buffer::new(width, height);
    let (sy, su, sv) = buf.strides();
    let (y_plane, u_plane, v_plane) = buf.data_mut();
    let w = width as usize;
    let h = height as usize;
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 4;
            let r = rgba[i] as f32;
            let g = rgba[i + 1] as f32;
            let b = rgba[i + 2] as f32;
            let yv = (0.257 * r + 0.504 * g + 0.098 * b + 16.0).clamp(0.0, 255.0) as u8;
            y_plane[y * sy as usize + x] = yv;
            if (y & 1) == 0 && (x & 1) == 0 {
                let u = (-0.148 * r - 0.291 * g + 0.439 * b + 128.0).clamp(0.0, 255.0) as u8;
                let v = (0.439 * r - 0.368 * g - 0.071 * b + 128.0).clamp(0.0, 255.0) as u8;
                let ux = x / 2;
                let uy = y / 2;
                u_plane[uy * su as usize + ux] = u;
                v_plane[uy * sv as usize + ux] = v;
            }
        }
    }
    buf
}

#[cfg(all(windows, feature = "livekit-media"))]
fn i420_to_rgba_scaled(
    i420: &livekit::webrtc::video_frame::I420Buffer,
    max_w: u32,
    max_h: u32,
) -> (u32, u32, Vec<u8>) {
    use livekit::webrtc::prelude::VideoBuffer;
    let src_w = i420.width();
    let src_h = i420.height();
    let (dst_w, dst_h) = fit_even(src_w, src_h, max_w, max_h);
    if dst_w == 0 || dst_h == 0 {
        return (0, 0, Vec::new());
    }
    let (sy, su, sv) = i420.strides();
    let (y_plane, u_plane, v_plane) = i420.data();
    let mut dst = vec![255u8; (dst_w * dst_h * 4) as usize];
    for y in 0..dst_h {
        let row_y = (y as u64 * src_h as u64 / dst_h as u64) as usize;
        let row_uv = row_y / 2;
        for x in 0..dst_w {
            let col_y = (x as u64 * src_w as u64 / dst_w as u64) as usize;
            let col_uv = col_y / 2;
            let yv = y_plane[row_y * sy as usize + col_y] as f32 - 16.0;
            let u = u_plane[row_uv * su as usize + col_uv] as f32 - 128.0;
            let v = v_plane[row_uv * sv as usize + col_uv] as f32 - 128.0;
            let c = 1.164 * yv;
            let r = (c + 1.596 * v).clamp(0.0, 255.0) as u8;
            let g = (c - 0.391 * u - 0.813 * v).clamp(0.0, 255.0) as u8;
            let b = (c + 2.018 * u).clamp(0.0, 255.0) as u8;
            let di = ((y * dst_w + x) * 4) as usize;
            dst[di] = r;
            dst[di + 1] = g;
            dst[di + 2] = b;
            dst[di + 3] = 255;
        }
    }
    (dst_w, dst_h, dst)
}
