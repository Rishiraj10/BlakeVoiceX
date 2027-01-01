//! Slint <-> client-core bridge.
//!
//! Owns the generated `AppWindow`, maps every [`UiState`] snapshot onto the properties declared in
//! `ui/app.slint` (and `ui/types.slint`), updates the Windows system tray voice state, and
//! forwards UI callbacks into `ClientHandle::send(Command)`.

slint::include_modules!();

use crate::platform;
use blakevoicex_client_core::{
    AttachmentId, AuthView, ChannelId, ChannelKind, ChannelView, ClientConfig, ClientHandle,
    Command, ConnectionUiState, DeliveryState, MessageId, MessageView, Permissions, PresenceStatus,
    SecretStore, ServiceKind, SpaceId, ToastLevel, TransportMode, TransportPath, UiState, UserId,
};
use slint::{Model, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Fallback accent color matching Stitch DESIGN.md accent (#7189F5).
const FALLBACK_COLOR: slint::Color = slint::Color::from_rgb_u8(0x71, 0x89, 0xF5);
const ROLE_OWNER_COLOR: slint::Color = slint::Color::from_rgb_u8(0xE5, 0xAC, 0x58);
const ROLE_MOD_COLOR: slint::Color = slint::Color::from_rgb_u8(0x71, 0x89, 0xF5);
const ROLE_MEMBER_COLOR: slint::Color = slint::Color::from_rgb_u8(0x42, 0xB8, 0x83);

/// Group consecutive messages from the same author within 5 minutes.
const MESSAGE_GROUP_WINDOW_MS: i64 = 5 * 60_000;

type PendingQuickDm = Arc<Mutex<Option<(UserId, String)>>>;

thread_local! {
    /// TrayHandle is main-thread-only on Windows; keep it here so `invoke_from_event_loop`
    /// closures can update voice menu items and tooltips without needing `Send`.
    static MAIN_TRAY: RefCell<Option<platform::TrayHandle>> = const { RefCell::new(None) };
    /// Remember the user's selected presence so Direct Messages and Friends (where `state.members`
    /// does not include `is_me`) never snap back to Online.
    static MY_PRESENCE: RefCell<Option<PresenceStatus>> = const { RefCell::new(None) };
    /// Keep one persistent `VecModel` for messages so edits, reactions, typing updates, and send
    /// confirmations mutate rows in place instead of swapping the `ModelRc` (which resets Slint's
    /// `ListView` scroll offset back to the top).
    static MESSAGES_MODEL: RefCell<Option<std::rc::Rc<VecModel<MessageItem>>>> =
        const { RefCell::new(None) };
}

/// Running desktop shell: window, client handle and platform helpers.
pub struct Shell {
    ui: AppWindow,
    handle: Arc<ClientHandle>,
    _ptt: Arc<platform::PttMonitor>,
    _media: Arc<crate::media::MediaController>,
    _call_timer: slint::Timer,
}

impl Shell {
    /// Spawn the client core, build the window and wire the bridge.
    pub fn start(
        config: ClientConfig,
        secrets: Arc<dyn SecretStore>,
        server_host: &str,
        profile: Option<&str>,
    ) -> Result<Self, blakevoicex_client_core::CoreError> {
        let is_demo = config.is_demo();
        let google_oauth_ready = matches!(
            &config.mode,
            blakevoicex_client_core::ClientMode::Cloud(cloud)
                if cloud
                    .google_client_id
                    .as_deref()
                    .map(|s| !s.trim().is_empty())
                    .unwrap_or(false)
        );
        let mode_label = if is_demo { "Demo" } else { "Cloud" };
        let app_title = match profile.filter(|p| !p.is_empty()) {
            Some(p) => format!("BlakeVoiceX [{p}]"),
            None => "BlakeVoiceX".to_owned(),
        };
        let handle = Arc::new(ClientHandle::spawn(config, secrets)?);
        let ui = AppWindow::new().map_err(|err| {
            blakevoicex_client_core::CoreError::Config(format!("could not create window: {err}"))
        })?;
        let pending_quick_dm: PendingQuickDm = Arc::new(Mutex::new(None));

        ui.set_app_title(app_title.into());
        ui.set_mode_demo(is_demo);
        ui.set_google_oauth_ready(google_oauth_ready);
        ui.set_mode_label(mode_label.into());
        ui.set_server_host(server_host.into());
        ui.set_app_version(env!("CARGO_PKG_VERSION").into());
        ui.set_ptt_key_label(platform::PTT_KEY_LABEL.into());
        ui.set_media_engine_live(crate::media::MEDIA_ENGINE_LIVE);

        let media = {
            let weak_status = ui.as_weak();
            let weak_level = ui.as_weak();
            let weak_frame = ui.as_weak();
            let weak_clear = ui.as_weak();
            Arc::new(crate::media::MediaController::start(
                handle.subscribe_voice_credentials(),
                crate::media::MediaCallbacks {
                    on_status: Arc::new(move |text| {
                        let weak = weak_status.clone();
                        let is_err = {
                            let lower = text.to_ascii_lowercase();
                            lower.contains("error")
                                || lower.contains("could not")
                                || lower.contains("no microphone")
                                || lower.contains("no speaker")
                                || lower.contains("no display")
                                || lower.contains("unsupported")
                                || lower.contains("warning")
                                || lower.contains("disconnected")
                        };
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = weak.upgrade() {
                                ui.set_media_status_is_error(is_err);
                                ui.set_media_status(text.into());
                            }
                        });
                    }),
                    on_mic_level: Arc::new(move |level| {
                        let weak = weak_level.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = weak.upgrade() {
                                ui.set_mic_level(level as i32);
                            }
                        });
                    }),
                    on_video_frame: Arc::new(move |slot, label, w, h, rgba| {
                        let weak = weak_frame.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = weak.upgrade() {
                                let buf =
                                    slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                                        &rgba, w, h,
                                    );
                                let img = slint::Image::from_rgba8(buf);
                                match slot {
                                    crate::media::VideoSlot::RemoteStage => {
                                        ui.set_video_frame(img);
                                        ui.set_video_frame_label(label.into());
                                        ui.set_has_video_frame(true);
                                    }
                                    crate::media::VideoSlot::LocalPreview => {
                                        ui.set_local_preview(img);
                                        ui.set_has_local_preview(true);
                                    }
                                }
                            }
                        });
                    }),
                    on_video_cleared: Arc::new(move |slot| {
                        let weak = weak_clear.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(ui) = weak.upgrade() {
                                match slot {
                                    crate::media::VideoSlot::RemoteStage => {
                                        ui.set_has_video_frame(false);
                                        ui.set_video_frame_label("".into());
                                    }
                                    crate::media::VideoSlot::LocalPreview => {
                                        ui.set_has_local_preview(false);
                                    }
                                }
                            }
                        });
                    }),
                },
            ))
        };

        // Tray icon: best effort, never blocks start-up.
        let tray = platform::spawn_tray({
            let weak = ui.as_weak();
            let handle = Arc::clone(&handle);
            move |event| match event {
                platform::TrayEvent::Open => {
                    let weak = weak.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak.upgrade() {
                            let _ = ui.show();
                            ui.window().set_minimized(false);
                        }
                    });
                }
                platform::TrayEvent::ToggleMute => {
                    let handle = Arc::clone(&handle);
                    let _ = slint::invoke_from_event_loop(move || {
                        let muted = handle.state().voice.muted;
                        let _ = handle.send(Command::SetMuted { muted: !muted });
                    });
                }
                platform::TrayEvent::LeaveVoice => {
                    let handle = Arc::clone(&handle);
                    let _ = slint::invoke_from_event_loop(move || {
                        let _ = handle.send(Command::LeaveVoice);
                    });
                }
                platform::TrayEvent::Quit => {
                    let _ = slint::invoke_from_event_loop(|| {
                        let _ = slint::quit_event_loop();
                    });
                }
            }
        });
        if let Some(tray) = tray {
            tray.set_tooltip(&format!("BlakeVoiceX — {mode_label} mode"));
            MAIN_TRAY.with(|slot| *slot.borrow_mut() = Some(tray));
        } else {
            tracing::info!("tray icon not available; running without it");
        }

        let initial = handle.state();
        apply_state(&ui, &initial, mode_label);
        populate_devices(&ui);
        spawn_state_pump(&ui, &handle, &pending_quick_dm, mode_label, &media);
        install_callbacks(&ui, &handle, &pending_quick_dm, &media);

        // Global push-to-talk monitor: X key -> SetPushToTalk, only while armed.
        let ptt = Arc::new({
            let handle = Arc::clone(&handle);
            platform::spawn_ptt_monitor(move |down| {
                let handle = Arc::clone(&handle);
                let _ = slint::invoke_from_event_loop(move || {
                    let _ = handle.send(Command::SetPushToTalk { active: down });
                });
            })
        });
        ui.on_arm_ptt({
            let ptt = Arc::clone(&ptt);
            let weak = ui.as_weak();
            move |armed| {
                tracing::info!(
                    armed,
                    "push-to-talk hotkey {}",
                    if armed { "armed" } else { "disarmed" }
                );
                ptt.set_armed(armed);
                if let Some(ui) = weak.upgrade() {
                    ui.set_hotkey_armed(armed);
                }
            }
        });

        let call_timer = slint::Timer::default();
        {
            let weak = ui.as_weak();
            let elapsed = std::cell::Cell::new(0u64);
            let last_chan = RefCell::new(String::new());
            call_timer.start(
                slint::TimerMode::Repeated,
                std::time::Duration::from_secs(1),
                move || {
                    let Some(ui) = weak.upgrade() else {
                        return;
                    };
                    if !ui.get_voice_connected() {
                        elapsed.set(0);
                        last_chan.borrow_mut().clear();
                        ui.set_voice_call_duration("".into());
                        return;
                    }
                    let cid = ui.get_voice_channel_id().to_string();
                    let mut prev = last_chan.borrow_mut();
                    if *prev != cid {
                        *prev = cid;
                        elapsed.set(0);
                    }
                    let secs = elapsed.get() + 1;
                    elapsed.set(secs);
                    let label = if secs >= 3600 {
                        format!("{}:{:02}:{:02}", secs / 3600, (secs % 3600) / 60, secs % 60)
                    } else {
                        format!("{}:{:02}", secs / 60, secs % 60)
                    };
                    ui.set_voice_call_duration(label.into());
                },
            );
        }

        Ok(Self {
            ui,
            handle,
            _ptt: ptt,
            _media: media,
            _call_timer: call_timer,
        })
    }

    /// Run the Slint event loop until the window closes or the tray Quit item is chosen.
    pub fn run(self) -> Result<(), slint::PlatformError> {
        let result = self.ui.run();
        tracing::info!("UI event loop finished");
        MAIN_TRAY.with(|slot| {
            let _ = slot.borrow_mut().take();
        });
        drop(self.handle);
        result
    }
}

// ---------------------------------------------------------------------------------------------
// State -> UI
// ---------------------------------------------------------------------------------------------

/// Push one coalesced state update loop: waits on the core watch channel, keeps only the newest
/// snapshot and wakes the event loop at most once per batch.
fn spawn_state_pump(
    ui: &AppWindow,
    handle: &Arc<ClientHandle>,
    pending_quick_dm: &PendingQuickDm,
    mode_label: &str,
    media: &Arc<crate::media::MediaController>,
) {
    let mut rx = handle.subscribe();
    let weak = ui.as_weak();
    let handle = Arc::clone(handle);
    let pending_quick_dm = Arc::clone(pending_quick_dm);
    let media = Arc::clone(media);
    let mode_label = mode_label.to_owned();
    let pending: Arc<Mutex<Option<Arc<UiState>>>> = Arc::new(Mutex::new(None));
    let scheduled = Arc::new(AtomicBool::new(false));

    let spawned = std::thread::Builder::new()
        .name("bvx-ui-pump".to_owned())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
            {
                Ok(rt) => rt,
                Err(err) => {
                    tracing::error!(%err, "could not start the UI pump runtime");
                    return;
                }
            };
            runtime.block_on(async move {
                loop {
                    if rx.changed().await.is_err() {
                        break;
                    }
                    let latest: Arc<UiState> = (*rx.borrow_and_update()).clone();
                    if let Ok(mut slot) = pending.lock() {
                        *slot = Some(latest);
                    }
                    if !scheduled.swap(true, Ordering::AcqRel) {
                        let weak = weak.clone();
                        let pending = Arc::clone(&pending);
                        let scheduled = Arc::clone(&scheduled);
                        let handle = Arc::clone(&handle);
                        let pending_quick_dm = Arc::clone(&pending_quick_dm);
                        let media = Arc::clone(&media);
                        let mode_label = mode_label.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            scheduled.store(false, Ordering::Release);
                            let state = pending.lock().ok().and_then(|mut slot| slot.take());
                            if let (Some(state), Some(ui)) = (state, weak.upgrade()) {
                                apply_state(&ui, &state, &mode_label);
                                sync_media_from_ui(&ui, &state, &media);
                                flush_pending_quick_dm(&state, &handle, &pending_quick_dm);
                            }
                        });
                    }
                }
            });
        });
    if let Err(err) = spawned {
        tracing::error!(%err, "could not start the UI state pump thread");
    }
}

fn flush_pending_quick_dm(
    state: &UiState,
    handle: &ClientHandle,
    pending_quick_dm: &PendingQuickDm,
) {
    if state.active_channel_kind != Some(ChannelKind::Dm) {
        return;
    }
    let active_partner = state
        .active_channel
        .as_ref()
        .and_then(|id| state.dms.iter().find(|d| &d.id == id))
        .and_then(|d| d.dm_user_id.as_ref());
    let Some(active_partner) = active_partner else {
        return;
    };
    let to_send = pending_quick_dm.lock().ok().and_then(|mut slot| {
        if slot.as_ref().map(|(uid, _)| uid) == Some(active_partner) {
            slot.take()
        } else {
            None
        }
    });
    if let Some((_, text)) = to_send {
        if let Err(err) = handle.send(Command::SendMessage {
            text,
            reply_to: None,
        }) {
            tracing::warn!(error = %err, "quick-dm send rejected");
        }
    }
}

/// Map a complete [`UiState`] snapshot onto the window properties.
pub fn apply_state(ui: &AppWindow, state: &UiState, mode_label: &str) {
    // ---- auth ----
    let (auth_screen, auth_busy, auth_error, auth_notice, username_email) = match &state.auth {
        AuthView::Restoring => (
            "restoring",
            false,
            String::new(),
            String::new(),
            String::new(),
        ),
        AuthView::SignedOut {
            busy,
            error,
            notice,
        } => (
            "signed-out",
            *busy,
            error.clone().unwrap_or_default(),
            notice.clone().unwrap_or_default(),
            String::new(),
        ),
        AuthView::NeedsUsername { email, busy, error } => (
            "username",
            *busy,
            error.clone().unwrap_or_default(),
            String::new(),
            email.clone(),
        ),
        AuthView::SignedIn { .. } => (
            "signed-in",
            false,
            String::new(),
            String::new(),
            String::new(),
        ),
    };
    ui.set_auth_screen(auth_screen.into());
    ui.set_auth_busy(auth_busy);
    ui.set_auth_error(auth_error.into());
    ui.set_auth_notice(auth_notice.into());
    ui.set_username_email(username_email.into());
    ui.set_signed_in(state.auth.is_signed_in());

    // ---- profile ----
    let my_presence = if !state.auth.is_signed_in() {
        MY_PRESENCE.with(|slot| *slot.borrow_mut() = None);
        PresenceStatus::Online
    } else if let Some(me) = state.members.iter().find(|m| m.is_me) {
        MY_PRESENCE.with(|slot| *slot.borrow_mut() = Some(me.presence));
        me.presence
    } else {
        MY_PRESENCE
            .with(|slot| *slot.borrow())
            .unwrap_or(PresenceStatus::Online)
    };
    if let Some(me) = &state.me {
        ui.set_me_name(me.name().into());
        ui.set_me_username(me.username.clone().into());
        ui.set_me_initial(initials(me.name()).into());
        ui.set_me_color(color_from_hex(&me.color));
    } else {
        ui.set_me_name("".into());
        ui.set_me_username("".into());
        ui.set_me_initial("".into());
        ui.set_me_color(FALLBACK_COLOR);
    }
    let email = match &state.auth {
        AuthView::SignedIn { email, .. } => email.clone().unwrap_or_default(),
        _ => String::new(),
    };
    ui.set_me_email(email.into());
    ui.set_me_presence(presence_str(my_presence).into());
    ui.set_unread_total(state.unread_total as i32);
    let dm_unread: u32 = state.dms.iter().map(|d| d.unread).sum();
    ui.set_dm_unread_total(dm_unread as i32);

    // ---- connection ----
    let connection_label = match state.connection.state {
        ConnectionUiState::Disconnected => "Offline",
        ConnectionUiState::Connecting => "Connecting…",
        ConnectionUiState::Online => "Online",
        ConnectionUiState::Reconnecting => "Reconnecting…",
        ConnectionUiState::Backup => "Backup mode",
    };
    ui.set_connection_state(connection_state_str(state.connection.state).into());
    ui.set_connection_label(connection_label.into());
    ui.set_connection_detail(state.connection.detail.clone().unwrap_or_default().into());

    let text_mode = transport_mode(&state.connection.transport, ServiceKind::Text);
    let voice_mode = transport_mode(&state.connection.transport, ServiceKind::Voice);
    let backup_text = matches!(text_mode.map(|m| m.path), Some(TransportPath::P2p));
    let backup_voice = matches!(voice_mode.map(|m| m.path), Some(TransportPath::P2p));
    let (text_label, text_detail) = transport_labels(text_mode, ServiceKind::Text);
    let (voice_label, voice_detail) = transport_labels(voice_mode, ServiceKind::Voice);
    ui.set_backup_text(backup_text);
    ui.set_backup_voice(backup_voice);
    ui.set_backup_banner(
        if backup_text {
            "Cloud limit reached — using the P2P backup path. Messages sync back when limits reset."
                .to_owned()
        } else {
            String::new()
        }
        .into(),
    );
    ui.set_transport_text_label(text_label.into());
    ui.set_transport_text_detail(text_detail.into());
    ui.set_transport_voice_label(voice_label.into());
    ui.set_transport_voice_detail(voice_detail.into());

    // ---- space / channel ----
    let active_channel_view = state
        .active_channel
        .as_ref()
        .and_then(|id| state.channel(id));
    let space_name = state
        .current_space_name
        .clone()
        .unwrap_or_else(|| "Direct messages".to_owned());
    let space_subtitle = if state.members.is_empty() {
        String::new()
    } else if state.members.len() == 1 {
        "1 member".to_owned()
    } else {
        format!("{} members", state.members.len())
    };
    ui.set_space_name(space_name.into());
    ui.set_space_subtitle(space_subtitle.into());
    ui.set_channel_name(state.active_channel_name.clone().unwrap_or_default().into());
    ui.set_channel_kind(
        match state.active_channel_kind {
            Some(ChannelKind::Text) => "text",
            Some(ChannelKind::Voice) => "voice",
            Some(ChannelKind::Dm) => "dm",
            None => "",
        }
        .into(),
    );
    ui.set_channel_topic(
        active_channel_view
            .and_then(|c| c.topic.clone())
            .unwrap_or_default()
            .into(),
    );
    ui.set_active_channel_id(
        state
            .active_channel
            .as_ref()
            .map(|id| id.0.clone())
            .unwrap_or_default()
            .into(),
    );
    ui.set_active_voice_count(
        active_channel_view
            .map(|c| c.voice_participant_count as i32)
            .unwrap_or(0),
    );
    ui.set_has_more_messages(state.has_more_messages);
    ui.set_message_count(state.messages.len() as i32);
    ui.set_can_send(state.auth.is_signed_in() && state.permissions.contains(Permissions::SEND));
    ui.set_can_invite(state.auth.is_signed_in() && state.active_space.is_some());
    ui.set_can_manage_channels(
        state.auth.is_signed_in()
            && (state.permissions.contains(Permissions::MANAGE_CHANNELS)
                || state.permissions.contains(Permissions::ADMINISTRATOR)),
    );
    ui.set_typing_text(typing_text(state).into());

    // ---- active DM header metadata ----
    if let Some(dm) = active_channel_view.filter(|c| c.kind == ChannelKind::Dm) {
        let uid_str = dm
            .dm_user_id
            .as_ref()
            .map(|u| u.0.clone())
            .unwrap_or_default();
        ui.set_active_dm_user_id(uid_str.clone().into());
        ui.set_active_dm_initial(initials(&dm.name).into());
        ui.set_active_dm_color(color_from_hex(&dm_color_hex(&uid_str)));
        ui.set_active_dm_presence(dm.dm_presence.map(presence_str).unwrap_or("offline").into());
    } else {
        ui.set_active_dm_user_id("".into());
        ui.set_active_dm_initial("".into());
        ui.set_active_dm_color(FALLBACK_COLOR);
        ui.set_active_dm_presence("".into());
    }

    // ---- models ----
    let mapped_members = member_items(state);
    let online_count = mapped_members.iter().filter(|m| m.online).count() as i32;
    let away_count = mapped_members.iter().filter(|m| m.away).count() as i32;
    let offline_count = mapped_members
        .iter()
        .filter(|m| !m.online && !m.away)
        .count() as i32;
    ui.set_members_online_count(online_count);
    ui.set_members_away_count(away_count);
    ui.set_members_offline_count(offline_count);

    ui.set_spaces(model(space_items(state)));
    ui.set_channels(model(channel_items(
        state
            .channels
            .iter()
            .filter(|c| c.kind == ChannelKind::Text),
    )));
    ui.set_voice_channels(model(channel_items(
        state
            .channels
            .iter()
            .filter(|c| c.kind == ChannelKind::Voice),
    )));
    ui.set_dms(model(channel_items(state.dms.iter())));
    sync_messages(ui, message_items(state));
    ui.set_members(model(mapped_members));
    ui.set_friends(model(friend_items(state)));
    ui.set_blocks(model(block_items(state)));
    ui.set_voice_participants(model(voice_participant_items(state)));
    ui.set_pending_attachments(model(pending_attachment_items(state)));
    ui.set_roles(model(role_summary_items(state)));

    // ---- voice ----
    let voice = &state.voice;
    let voice_channel_name = voice
        .channel_name
        .clone()
        .or_else(|| {
            voice
                .channel_id
                .as_ref()
                .and_then(|id| state.channel(id))
                .map(|c| c.name.clone())
        })
        .unwrap_or_default();
    ui.set_voice_connected(voice.connected);
    ui.set_voice_channel_id(
        voice
            .channel_id
            .as_ref()
            .map(|id| id.0.clone())
            .unwrap_or_default()
            .into(),
    );
    ui.set_voice_channel_name(voice_channel_name.clone().into());
    ui.set_voice_muted(voice.muted);
    ui.set_voice_deafened(voice.deafened);
    ui.set_voice_ptt(voice.ptt_active);
    ui.set_voice_sharing(voice.screen_sharing);
    ui.set_voice_simulated(voice.simulated);
    let remote_sharer = voice
        .participants
        .iter()
        .find(|p| p.screen_sharing && !p.is_me);
    ui.set_remote_sharing(remote_sharer.is_some());
    ui.set_remote_sharer_name(
        remote_sharer
            .map(|p| p.name.clone())
            .unwrap_or_default()
            .into(),
    );
    ui.set_voice_warning(voice.warning.clone().unwrap_or_default().into());

    // Keep tray menu in sync with voice state
    MAIN_TRAY.with(|slot| {
        if let Some(tray) = slot.borrow().as_ref() {
            tray.set_voice_state(
                voice.connected,
                voice.muted,
                &voice_channel_name,
                mode_label,
            );
        }
    });

    // ---- toast / invite ----
    match &state.toast {
        Some(toast) => {
            ui.set_toast_visible(true);
            ui.set_toast_text(toast.text.clone().into());
            ui.set_toast_level(
                match toast.level {
                    ToastLevel::Info => "info",
                    ToastLevel::Success => "success",
                    ToastLevel::Warning => "warning",
                    ToastLevel::Error => "error",
                }
                .into(),
            );
        }
        None => {
            ui.set_toast_visible(false);
            ui.set_toast_text("".into());
            ui.set_toast_level("info".into());
        }
    }
    match &state.invite {
        Some(invite) => {
            ui.set_invite_visible(true);
            ui.set_invite_code(invite.code.clone().into());
            ui.set_invite_space(invite.space_name.clone().into());
            ui.set_invite_expires(invite.expires_label.clone().unwrap_or_default().into());
        }
        None => {
            ui.set_invite_visible(false);
            ui.set_invite_code("".into());
            ui.set_invite_space("".into());
            ui.set_invite_expires("".into());
        }
    }
}

fn model<T: Clone + 'static>(items: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items))
}

fn sync_messages(ui: &AppWindow, items: Vec<MessageItem>) {
    MESSAGES_MODEL.with(|slot| {
        let mut borrow = slot.borrow_mut();
        if let Some(vec_model) = borrow.as_ref() {
            let existing_len = vec_model.row_count();
            let new_len = items.len();
            let common = existing_len.min(new_len);
            for (idx, next) in items.iter().take(common).enumerate() {
                if vec_model.row_data(idx).as_ref() != Some(next) {
                    vec_model.set_row_data(idx, next.clone());
                }
            }
            for item in items.into_iter().skip(existing_len) {
                vec_model.push(item);
            }
            while vec_model.row_count() > new_len {
                vec_model.remove(vec_model.row_count() - 1);
            }
        } else {
            let vec_model = std::rc::Rc::new(VecModel::from(items));
            ui.set_messages(ModelRc::from(vec_model.clone()));
            *borrow = Some(vec_model);
        }
    });
}

fn space_items(state: &UiState) -> Vec<SpaceItem> {
    state
        .spaces
        .iter()
        .map(|space| SpaceItem {
            id: space.id.0.clone().into(),
            name: space.name.clone().into(),
            initial: initials(&space.name).into(),
            unread: space.unread as i32,
            active: space.is_active,
        })
        .collect()
}

fn channel_items<'a>(channels: impl Iterator<Item = &'a ChannelView>) -> Vec<ChannelItem> {
    channels
        .map(|channel| {
            let uid_str = channel
                .dm_user_id
                .as_ref()
                .map(|u| u.0.clone())
                .unwrap_or_default();
            ChannelItem {
                id: channel.id.0.clone().into(),
                name: channel.name.clone().into(),
                glyph: match channel.kind {
                    ChannelKind::Text => "#".to_owned(),
                    ChannelKind::Voice => "🔊".to_owned(),
                    ChannelKind::Dm => "@".to_owned(),
                }
                .into(),
                unread: channel.unread as i32,
                active: channel.is_active,
                voice_count: channel.voice_participant_count as i32,
                dm_user_id: uid_str.clone().into(),
                dm_initial: if channel.kind == ChannelKind::Dm {
                    initials(&channel.name).into()
                } else {
                    "".into()
                },
                dm_color: if channel.kind == ChannelKind::Dm {
                    color_from_hex(&dm_color_hex(&uid_str))
                } else {
                    FALLBACK_COLOR
                },
                dm_presence: channel.dm_presence.map(presence_str).unwrap_or("").into(),
            }
        })
        .collect()
}

fn message_items(state: &UiState) -> Vec<MessageItem> {
    state
        .messages
        .iter()
        .enumerate()
        .map(|(idx, message)| {
            let grouped = if idx == 0 {
                false
            } else {
                let prev = &state.messages[idx - 1];
                prev.author_id == message.author_id
                    && message.reply_to.is_none()
                    && !matches!(prev.delivery, DeliveryState::Failed(_))
                    && !matches!(message.delivery, DeliveryState::Failed(_))
                    && (message.created_at - prev.created_at).abs() <= MESSAGE_GROUP_WINDOW_MS
            };
            let first_att = message.attachments.first();
            let extra_att = message.attachments.len().saturating_sub(1) as i32;
            let react_slot = |slot: usize| -> (SharedString, i32, bool) {
                message
                    .reactions
                    .get(slot)
                    .map(|r| (r.emoji.clone().into(), r.count as i32, r.reacted_by_me))
                    .unwrap_or_else(|| ("".into(), 0, false))
            };
            let (r0_emoji, r0_count, r0_mine) = react_slot(0);
            let (r1_emoji, r1_count, r1_mine) = react_slot(1);
            let (r2_emoji, r2_count, r2_mine) = react_slot(2);
            let (r3_emoji, r3_count, r3_mine) = react_slot(3);

            MessageItem {
                id: message.id.0.clone().into(),
                author_name: message.author_name.clone().into(),
                initial: initials(&message.author_name).into(),
                color: color_from_hex(&message.author_color),
                text: message.text.clone().into(),
                time: message.time_label.clone().into(),
                edited: message.edited,
                is_own: message.is_own,
                pending: matches!(message.delivery, DeliveryState::Pending),
                failed: matches!(message.delivery, DeliveryState::Failed(_)),
                grouped,
                has_reply: message.reply_to.is_some(),
                reply_author: message
                    .reply_to
                    .as_ref()
                    .map(|r| r.author_name.clone())
                    .unwrap_or_default()
                    .into(),
                reply_text: message
                    .reply_to
                    .as_ref()
                    .map(|r| r.text.clone())
                    .unwrap_or_default()
                    .into(),
                can_edit: message.can_edit,
                can_delete: message.can_delete,
                has_attachment: first_att.is_some(),
                attachment_id: first_att.map(|a| a.id.0.clone()).unwrap_or_default().into(),
                attachment_name: first_att.map(|a| a.name.clone()).unwrap_or_default().into(),
                attachment_size: first_att
                    .map(|a| a.size_label.clone())
                    .unwrap_or_default()
                    .into(),
                attachment_extra: extra_att,
                attachments_label: attachments_label(message).into(),
                reactions_label: message
                    .reactions
                    .iter()
                    .map(|reaction| format!("{} {}", reaction.emoji, reaction.count))
                    .collect::<Vec<_>>()
                    .join("   ")
                    .into(),
                reaction_count: message.reactions.len() as i32,
                r0_emoji,
                r0_count,
                r0_mine,
                r1_emoji,
                r1_count,
                r1_mine,
                r2_emoji,
                r2_count,
                r2_mine,
                r3_emoji,
                r3_count,
                r3_mine,
            }
        })
        .collect()
}

fn attachments_label(message: &MessageView) -> String {
    let Some(first) = message.attachments.first() else {
        return String::new();
    };
    let mut label = format!("{} · {}", first.name, first.size_label);
    if message.attachments.len() > 1 {
        label.push_str(&format!(" +{}", message.attachments.len() - 1));
    }
    label
}

fn member_items(state: &UiState) -> Vec<MemberItem> {
    let voice_channel_name = state.voice.channel_name.clone().unwrap_or_default();
    state
        .members
        .iter()
        .map(|member| {
            let presence = member.presence;
            let role_tag = if member.is_owner {
                "OWNER"
            } else if member.role_name.to_ascii_lowercase().contains("mod") {
                "MOD"
            } else {
                ""
            };
            let role_color = role_color_for(member.is_owner, &member.role_name);
            let vp = if state.voice.connected {
                state
                    .voice
                    .participants
                    .iter()
                    .find(|p| p.user_id == member.user_id)
            } else {
                None
            };
            MemberItem {
                id: member.user_id.0.clone().into(),
                name: member.name().to_owned().into(),
                username: member.username.clone().into(),
                initial: initials(member.name()).into(),
                color: color_from_hex(&member.color),
                role_name: member.role_name.clone().into(),
                role_tag: role_tag.into(),
                role_color,
                presence: presence_str(presence).into(),
                online: matches!(presence, PresenceStatus::Online),
                away: matches!(
                    presence,
                    PresenceStatus::Away | PresenceStatus::DoNotDisturb
                ),
                is_me: member.is_me,
                is_owner: member.is_owner,
                in_voice: vp.is_some(),
                voice_channel: if vp.is_some() {
                    voice_channel_name.clone().into()
                } else {
                    "".into()
                },
                voice_speaking: vp.map(|p| p.speaking).unwrap_or(false),
                voice_muted: vp.map(|p| p.muted).unwrap_or(false),
                voice_deafened: vp.map(|p| p.deafened).unwrap_or(false),
            }
        })
        .collect()
}

fn friend_items(state: &UiState) -> Vec<FriendItem> {
    state
        .friends
        .iter()
        .map(|f| FriendItem {
            id: f.user_id.0.clone().into(),
            name: f.name().to_owned().into(),
            username: f.username.clone().into(),
            initial: initials(f.name()).into(),
            color: color_from_hex(&f.color),
            presence: presence_str(f.presence).into(),
            online: matches!(f.presence, PresenceStatus::Online),
        })
        .collect()
}

fn block_items(state: &UiState) -> Vec<FriendItem> {
    state
        .blocks
        .iter()
        .map(|b| FriendItem {
            id: b.user_id.0.clone().into(),
            name: b.name().to_owned().into(),
            username: b.username.clone().into(),
            initial: initials(b.name()).into(),
            color: color_from_hex(&b.color),
            presence: "offline".into(),
            online: false,
        })
        .collect()
}

fn populate_devices(ui: &AppWindow) {
    let mics: Vec<SharedString> = platform::enumerate_audio_inputs()
        .into_iter()
        .map(SharedString::from)
        .collect();
    let outs: Vec<SharedString> = platform::enumerate_audio_outputs()
        .into_iter()
        .map(SharedString::from)
        .collect();
    ui.set_mic_devices(model(mics));
    ui.set_out_devices(model(outs));
    ui.set_mic_device_idx(0);
    ui.set_out_device_idx(0);

    let weak = ui.as_weak();
    let _ = std::thread::Builder::new()
        .name("bvx-cam-detect".to_owned())
        .spawn(move || {
            let cams: Vec<SharedString> = platform::enumerate_cameras()
                .into_iter()
                .map(SharedString::from)
                .collect();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(ui) = weak.upgrade() {
                    ui.set_cam_devices(model(cams));
                    ui.set_cam_device_idx(0);
                }
            });
        });
}

fn role_summary_items(state: &UiState) -> Vec<RoleSummaryItem> {
    let mut roles: Vec<RoleSummaryItem> = Vec::new();
    for member in &state.members {
        let perms = if member.is_owner {
            Permissions::ALL
        } else {
            member.permissions
        };
        if let Some(existing) = roles
            .iter_mut()
            .find(|r| r.id.as_str() == member.role_id.as_str())
        {
            existing.member_count += 1;
            continue;
        }
        roles.push(RoleSummaryItem {
            id: member.role_id.0.clone().into(),
            name: member.role_name.clone().into(),
            color: role_color_for(member.is_owner, &member.role_name),
            member_count: 1,
            perm_view: perms.contains(Permissions::VIEW),
            perm_send: perms.contains(Permissions::SEND),
            perm_manage_messages: perms.contains(Permissions::MANAGE_MESSAGES),
            perm_connect: perms.contains(Permissions::CONNECT),
            perm_speak: perms.contains(Permissions::SPEAK),
            perm_share_screen: perms.contains(Permissions::SHARE_SCREEN),
            perm_kick: perms.contains(Permissions::KICK),
            perm_ban: perms.contains(Permissions::BAN),
            perm_manage_channels: perms.contains(Permissions::MANAGE_CHANNELS),
            perm_admin: perms.contains(Permissions::ADMINISTRATOR),
        });
    }
    roles
}

fn role_color_for(is_owner: bool, role_name: &str) -> slint::Color {
    if is_owner {
        ROLE_OWNER_COLOR
    } else if role_name.to_ascii_lowercase().contains("mod") {
        ROLE_MOD_COLOR
    } else {
        ROLE_MEMBER_COLOR
    }
}

fn voice_participant_items(state: &UiState) -> Vec<VoiceParticipantItem> {
    state
        .voice
        .participants
        .iter()
        .map(|participant| VoiceParticipantItem {
            id: participant.user_id.0.clone().into(),
            name: participant.name.clone().into(),
            initial: initials(&participant.name).into(),
            color: color_from_hex(&participant.color),
            muted: participant.muted,
            deafened: participant.deafened,
            speaking: participant.speaking,
            sharing: participant.screen_sharing,
            is_me: participant.is_me,
        })
        .collect()
}

fn pending_attachment_items(state: &UiState) -> Vec<AttachmentItem> {
    state
        .pending_attachments
        .iter()
        .map(|attachment| AttachmentItem {
            id: attachment.id.0.clone().into(),
            name: attachment.name.clone().into(),
            size_label: attachment.size_label.clone().into(),
        })
        .collect()
}

fn typing_text(state: &UiState) -> String {
    let names: Vec<&str> = state.typing.iter().map(|t| t.user_name.as_str()).collect();
    match names.len() {
        0 => String::new(),
        1 => format!("{} is typing…", names[0]),
        _ => format!("{} are typing…", names.join(", ")),
    }
}

fn transport_mode(modes: &[TransportMode], service: ServiceKind) -> Option<&TransportMode> {
    modes.iter().find(|mode| mode.service == service)
}

fn transport_labels(mode: Option<&TransportMode>, service: ServiceKind) -> (String, String) {
    match mode {
        Some(mode) => {
            let (label, default_detail) = match mode.path {
                TransportPath::Cloud => (
                    "Cloud",
                    match service {
                        ServiceKind::Text => "Cloudflare Worker + SQLite hub",
                        ServiceKind::Voice => "LiveKit Cloud (tokens only)",
                    },
                ),
                TransportPath::P2p => ("P2P backup", "Signed peer-to-peer backup"),
            };
            (
                label.to_owned(),
                mode.detail
                    .clone()
                    .unwrap_or_else(|| default_detail.to_owned()),
            )
        }
        None => ("Cloud".to_owned(), String::new()),
    }
}

fn connection_state_str(state: ConnectionUiState) -> &'static str {
    match state {
        ConnectionUiState::Disconnected => "disconnected",
        ConnectionUiState::Connecting => "connecting",
        ConnectionUiState::Online => "online",
        ConnectionUiState::Reconnecting => "reconnecting",
        ConnectionUiState::Backup => "backup",
    }
}

fn presence_str(status: PresenceStatus) -> &'static str {
    match status {
        PresenceStatus::Online => "online",
        PresenceStatus::Away => "away",
        PresenceStatus::DoNotDisturb => "dnd",
        PresenceStatus::Offline => "offline",
    }
}

fn parse_presence(status: &str) -> PresenceStatus {
    match status {
        "online" => PresenceStatus::Online,
        "away" => PresenceStatus::Away,
        "dnd" => PresenceStatus::DoNotDisturb,
        _ => PresenceStatus::Offline,
    }
}

/// Deterministic slate-friendly avatar tint for a user id when no profile hex is present.
fn dm_color_hex(id: &str) -> String {
    const PALETTE: [&str; 6] = [
        "#3A445C", "#35495E", "#433E58", "#324A47", "#4D423A", "#4A3A47",
    ];
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in id.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    PALETTE[(hash % PALETTE.len() as u64) as usize].to_owned()
}

/// 1-2 uppercase initials derived from a display name.
fn initials(name: &str) -> String {
    let mut words = name
        .split(|c: char| c.is_whitespace() || c == '_' || c == '-' || c == '.')
        .filter(|word| !word.is_empty());
    let first = words.next().unwrap_or("");
    let second = words.next();
    let mut out = String::new();
    if let Some(ch) = first.chars().next() {
        out.extend(ch.to_uppercase());
    }
    if let Some(second) = second {
        if let Some(ch) = second.chars().next() {
            out.extend(ch.to_uppercase());
        }
    } else if let Some(ch) = first.chars().nth(1) {
        out.extend(ch.to_uppercase());
    }
    if out.is_empty() {
        out.push('?');
    }
    out
}

/// Parse `#RRGGBB` (or `RRGGBB`) into a Slint color; fall back to the accent color.
fn color_from_hex(hex: &str) -> slint::Color {
    let trimmed = hex.trim().trim_start_matches('#');
    if trimmed.len() != 6 {
        return FALLBACK_COLOR;
    }
    u32::from_str_radix(trimmed, 16)
        .map(|value| {
            slint::Color::from_rgb_u8(
                ((value >> 16) & 0xFF) as u8,
                ((value >> 8) & 0xFF) as u8,
                (value & 0xFF) as u8,
            )
        })
        .unwrap_or(FALLBACK_COLOR)
}

// ---------------------------------------------------------------------------------------------
// UI -> commands
// ---------------------------------------------------------------------------------------------

fn sync_media_from_ui(ui: &AppWindow, state: &UiState, media: &crate::media::MediaController) {
    let mic_idx = ui.get_mic_device_idx().max(0) as usize;
    let out_idx = ui.get_out_device_idx().max(0) as usize;
    let cam_idx = ui.get_cam_device_idx().max(0) as usize;
    let mic_name = ui
        .get_mic_devices()
        .row_data(mic_idx)
        .map(|s| s.to_string())
        .unwrap_or_default();
    let out_name = ui
        .get_out_devices()
        .row_data(out_idx)
        .map(|s| s.to_string())
        .unwrap_or_default();
    let input_volume = ui.get_input_volume().clamp(0, 100) as u8;
    let output_volume = ui.get_output_volume().clamp(0, 100) as u8;
    let camera_on = ui.get_camera_on_live();
    let noise_cancel = ui.get_noise_cancel_live();
    let share_target = ui.get_share_target().to_string();
    let share_res = ui.get_share_res().to_string();
    let share_fps = ui.get_share_fps().clamp(15, 30) as u32;
    let share_audio_muted = ui.get_share_audio_muted();
    let muted = state.voice.muted;
    let deafened = state.voice.deafened;
    let ptt_active = state.voice.ptt_active;
    let screen_sharing = state.voice.screen_sharing;

    media.update_settings(|s| {
        s.muted = muted;
        s.deafened = deafened;
        s.ptt_active = ptt_active;
        s.noise_cancel = noise_cancel;
        s.camera_on = camera_on;
        s.screen_sharing = screen_sharing;
        s.share_target = share_target;
        s.share_res = share_res;
        s.share_fps = share_fps;
        s.share_audio_muted = share_audio_muted;
        s.mic_device_name = mic_name;
        s.out_device_name = out_name;
        s.cam_device_idx = cam_idx;
        s.input_volume = input_volume;
        s.output_volume = output_volume;
    });
}

fn install_callbacks(
    ui: &AppWindow,
    handle: &Arc<ClientHandle>,
    pending_quick_dm: &PendingQuickDm,
    media: &Arc<crate::media::MediaController>,
) {
    macro_rules! send {
        ($closure:expr) => {{
            let handle = Arc::clone(handle);
            move || {
                let command = $closure;
                let name = command.name();
                if let Err(err) = handle.send(command) {
                    tracing::warn!(error = %err, command = name, "command rejected");
                }
            }
        }};
    }

    ui.on_sign_in({
        let handle = Arc::clone(handle);
        move |email: SharedString, password: SharedString| {
            let command = Command::SignIn {
                email: email.to_string(),
                password: password.to_string(),
            };
            if let Err(err) = handle.send(command) {
                tracing::warn!(error = %err, "sign-in rejected");
            }
        }
    });
    ui.on_sign_in_google(send!(Command::SignInWithGoogle));
    ui.on_sign_up({
        let handle = Arc::clone(handle);
        move |email: SharedString, password: SharedString| {
            let command = Command::SignUp {
                email: email.to_string(),
                password: password.to_string(),
            };
            if let Err(err) = handle.send(command) {
                tracing::warn!(error = %err, "sign-up rejected");
            }
        }
    });
    ui.on_reset_password({
        let handle = Arc::clone(handle);
        move |email: SharedString| {
            let command = Command::ResetPassword {
                email: email.to_string(),
            };
            if let Err(err) = handle.send(command) {
                tracing::warn!(error = %err, "reset-password rejected");
            }
        }
    });
    ui.on_submit_username({
        let handle = Arc::clone(handle);
        move |username: SharedString| {
            let command = Command::SubmitUsername {
                username: username.to_string(),
            };
            if let Err(err) = handle.send(command) {
                tracing::warn!(error = %err, "submit-username rejected");
            }
        }
    });
    ui.on_sign_out(send!(Command::SignOut));
    ui.on_dismiss_toast(send!(Command::DismissToast));
    ui.on_select_space({
        let handle = Arc::clone(handle);
        move |id: SharedString| {
            let command = Command::SelectSpace {
                space_id: SpaceId::from(id.to_string()),
            };
            if let Err(err) = handle.send(command) {
                tracing::warn!(error = %err, "select-space rejected");
            }
        }
    });
    ui.on_open_channel({
        let handle = Arc::clone(handle);
        move |id: SharedString| {
            let command = Command::OpenChannel {
                channel_id: ChannelId::from(id.to_string()),
            };
            if let Err(err) = handle.send(command) {
                tracing::warn!(error = %err, "open-channel rejected");
            }
        }
    });
    ui.on_load_older(send!(Command::LoadOlder));
    ui.on_refresh(send!(Command::Refresh));
    ui.on_send_message({
        let handle = Arc::clone(handle);
        move |text: SharedString, reply_to: SharedString| {
            let reply_to = if reply_to.is_empty() {
                None
            } else {
                Some(MessageId::from(reply_to.to_string()))
            };
            let command = Command::SendMessage {
                text: text.to_string(),
                reply_to,
            };
            if let Err(err) = handle.send(command) {
                tracing::warn!(error = %err, "send-message rejected");
            }
        }
    });
    ui.on_retry_message({
        let handle = Arc::clone(handle);
        move |id: SharedString| {
            let command = Command::RetryMessage {
                message_id: MessageId::from(id.to_string()),
            };
            if let Err(err) = handle.send(command) {
                tracing::warn!(error = %err, "retry-message rejected");
            }
        }
    });
    ui.on_edit_message({
        let handle = Arc::clone(handle);
        move |id: SharedString, text: SharedString| {
            let command = Command::EditMessage {
                message_id: MessageId::from(id.to_string()),
                text: text.to_string(),
            };
            if let Err(err) = handle.send(command) {
                tracing::warn!(error = %err, "edit-message rejected");
            }
        }
    });
    ui.on_delete_message({
        let handle = Arc::clone(handle);
        move |id: SharedString| {
            let command = Command::DeleteMessage {
                message_id: MessageId::from(id.to_string()),
            };
            if let Err(err) = handle.send(command) {
                tracing::warn!(error = %err, "delete-message rejected");
            }
        }
    });
    ui.on_toggle_reaction({
        let handle = Arc::clone(handle);
        move |id: SharedString, emoji: SharedString| {
            let command = Command::ToggleReaction {
                message_id: MessageId::from(id.to_string()),
                emoji: emoji.to_string(),
            };
            if let Err(err) = handle.send(command) {
                tracing::warn!(error = %err, "toggle-reaction rejected");
            }
        }
    });
    ui.on_notify_typing(send!(Command::NotifyTyping));
    ui.on_mark_read(send!(Command::MarkRead));
    ui.on_pick_attachment({
        let handle = Arc::clone(handle);
        move || {
            let handle = Arc::clone(&handle);
            let spawned = std::thread::Builder::new()
                .name("bvx-file-dialog".to_owned())
                .spawn(move || {
                    if let Some(path) = platform::pick_file() {
                        if let Err(err) = handle.send(Command::UploadAttachment { path }) {
                            tracing::warn!(error = %err, "upload-attachment rejected");
                        }
                    }
                });
            if let Err(err) = spawned {
                tracing::warn!(%err, "could not open the file dialog thread");
            }
        }
    });
    ui.on_upload_attachment({
        let handle = Arc::clone(handle);
        move |path: SharedString| {
            let command = Command::UploadAttachment {
                path: std::path::PathBuf::from(path.as_str()),
            };
            if let Err(err) = handle.send(command) {
                tracing::warn!(error = %err, "upload-attachment rejected");
            }
        }
    });
    ui.on_remove_pending_attachment({
        let handle = Arc::clone(handle);
        move |id: SharedString| {
            let command = Command::RemovePendingAttachment {
                attachment_id: AttachmentId::from(id.to_string()),
            };
            if let Err(err) = handle.send(command) {
                tracing::warn!(error = %err, "remove-pending-attachment rejected");
            }
        }
    });
    ui.on_download_attachment({
        let handle = Arc::clone(handle);
        move |id: SharedString| {
            let command = Command::DownloadAttachment {
                attachment_id: AttachmentId::from(id.to_string()),
            };
            if let Err(err) = handle.send(command) {
                tracing::warn!(error = %err, "download-attachment rejected");
            }
        }
    });
    ui.on_create_space({
        let handle = Arc::clone(handle);
        move |name: SharedString| {
            let command = Command::CreateSpace {
                name: name.to_string(),
            };
            if let Err(err) = handle.send(command) {
                tracing::warn!(error = %err, "create-space rejected");
            }
        }
    });
    ui.on_create_channel({
        let handle = Arc::clone(handle);
        move |name: SharedString, kind: SharedString| {
            let command = Command::CreateChannel {
                name: name.to_string(),
                kind: if kind.as_str() == "voice" {
                    ChannelKind::Voice
                } else {
                    ChannelKind::Text
                },
            };
            if let Err(err) = handle.send(command) {
                tracing::warn!(error = %err, "create-channel rejected");
            }
        }
    });
    ui.on_create_invite(send!(Command::CreateInvite));
    ui.on_clear_invite(send!(Command::ClearInvite));
    ui.on_join_space({
        let handle = Arc::clone(handle);
        move |code: SharedString| {
            let command = Command::JoinSpace {
                code: code.to_string(),
            };
            if let Err(err) = handle.send(command) {
                tracing::warn!(error = %err, "join-space rejected");
            }
        }
    });
    ui.on_create_dm({
        let handle = Arc::clone(handle);
        move |user_id: SharedString| {
            let command = Command::CreateDm {
                user_id: UserId::from(user_id.to_string()),
            };
            if let Err(err) = handle.send(command) {
                tracing::warn!(error = %err, "create-dm rejected");
            }
        }
    });
    ui.on_kick_member({
        let handle = Arc::clone(handle);
        move |user_id: SharedString| {
            let command = Command::KickMember {
                user_id: UserId::from(user_id.to_string()),
            };
            if let Err(err) = handle.send(command) {
                tracing::warn!(error = %err, "kick-member rejected");
            }
        }
    });
    ui.on_add_friend({
        let handle = Arc::clone(handle);
        move |username: SharedString| {
            let command = Command::AddFriend {
                username: username.to_string(),
            };
            if let Err(err) = handle.send(command) {
                tracing::warn!(error = %err, "add-friend rejected");
            }
        }
    });
    ui.on_remove_friend({
        let handle = Arc::clone(handle);
        move |user_id: SharedString| {
            let command = Command::RemoveFriend {
                user_id: UserId::from(user_id.to_string()),
            };
            if let Err(err) = handle.send(command) {
                tracing::warn!(error = %err, "remove-friend rejected");
            }
        }
    });
    ui.on_block_user({
        let handle = Arc::clone(handle);
        move |user_id: SharedString| {
            let command = Command::BlockUser {
                user_id: UserId::from(user_id.to_string()),
            };
            if let Err(err) = handle.send(command) {
                tracing::warn!(error = %err, "block-user rejected");
            }
        }
    });
    ui.on_unblock_user({
        let handle = Arc::clone(handle);
        move |user_id: SharedString| {
            let command = Command::UnblockUser {
                user_id: UserId::from(user_id.to_string()),
            };
            if let Err(err) = handle.send(command) {
                tracing::warn!(error = %err, "unblock-user rejected");
            }
        }
    });
    ui.on_refresh_devices({
        let weak = ui.as_weak();
        move || {
            if let Some(ui) = weak.upgrade() {
                populate_devices(&ui);
            }
        }
    });
    ui.on_refresh_share_sources({
        let weak = ui.as_weak();
        move || {
            if let Some(ui) = weak.upgrade() {
                ui.set_share_sources_loading(true);
            }
            let weak_bg = weak.clone();
            let _ = std::thread::Builder::new()
                .name("bvx-share-enum".to_owned())
                .spawn(move || {
                    let (windows, monitors) = crate::media::enumerate_share_sources();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak_bg.upgrade() {
                            let to_item = |p: crate::media::ShareSourcePreview| {
                                let has_thumb = p.width > 0
                                    && p.height > 0
                                    && p.rgba.len() == (p.width * p.height * 4) as usize;
                                let thumb = if has_thumb {
                                    let buf =
                                        slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                                            &p.rgba, p.width, p.height,
                                        );
                                    slint::Image::from_rgba8(buf)
                                } else {
                                    slint::Image::default()
                                };
                                ShareSourceItem {
                                    id: p.id.into(),
                                    title: p.title.into(),
                                    width: p.width as i32,
                                    height: p.height as i32,
                                    has_thumb,
                                    thumb,
                                }
                            };
                            ui.set_share_windows(model(
                                windows.into_iter().map(to_item).collect(),
                            ));
                            ui.set_share_screens(model(
                                monitors.into_iter().map(to_item).collect(),
                            ));
                            ui.set_share_sources_loading(false);
                        }
                    });
                });
        }
    });
    ui.on_quick_dm({
        let handle = Arc::clone(handle);
        let pending_quick_dm = Arc::clone(pending_quick_dm);
        move |user_id: SharedString, text: SharedString| {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return;
            }
            let uid = UserId::from(user_id.to_string());
            if let Ok(mut slot) = pending_quick_dm.lock() {
                *slot = Some((uid.clone(), trimmed.to_owned()));
            }
            if let Err(err) = handle.send(Command::CreateDm { user_id: uid }) {
                tracing::warn!(error = %err, "quick-dm create rejected");
            }
        }
    });
    ui.on_set_presence({
        let handle = Arc::clone(handle);
        let ui_weak = ui.as_weak();
        move |status: SharedString| {
            let parsed = parse_presence(status.as_str());
            MY_PRESENCE.with(|slot| *slot.borrow_mut() = Some(parsed));
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_me_presence(presence_str(parsed).into());
            }
            let command = Command::SetPresence { status: parsed };
            if let Err(err) = handle.send(command) {
                tracing::warn!(error = %err, "set-presence rejected");
            }
        }
    });
    ui.on_join_voice({
        let handle = Arc::clone(handle);
        move |channel_id: SharedString| {
            let command = Command::JoinVoice {
                channel_id: ChannelId::from(channel_id.to_string()),
            };
            if let Err(err) = handle.send(command) {
                tracing::warn!(error = %err, "join-voice rejected");
            }
        }
    });
    ui.on_leave_voice(send!(Command::LeaveVoice));
    ui.on_set_muted({
        let handle = Arc::clone(handle);
        move |muted| {
            let command = Command::SetMuted { muted };
            if let Err(err) = handle.send(command) {
                tracing::warn!(error = %err, "set-muted rejected");
            }
        }
    });
    ui.on_set_deafened({
        let handle = Arc::clone(handle);
        move |deafened| {
            let command = Command::SetDeafened { deafened };
            if let Err(err) = handle.send(command) {
                tracing::warn!(error = %err, "set-deafened rejected");
            }
        }
    });
    ui.on_set_ptt({
        let handle = Arc::clone(handle);
        move |active| {
            let command = Command::SetPushToTalk { active };
            if let Err(err) = handle.send(command) {
                tracing::warn!(error = %err, "set-ptt rejected");
            }
        }
    });
    ui.on_set_screen_sharing({
        let handle = Arc::clone(handle);
        move |active| {
            let command = Command::SetScreenSharing { active };
            if let Err(err) = handle.send(command) {
                tracing::warn!(error = %err, "set-screen-sharing rejected");
            }
        }
    });
    ui.on_media_settings_changed({
        let weak = ui.as_weak();
        let handle = Arc::clone(handle);
        let media = Arc::clone(media);
        move || {
            if let Some(ui) = weak.upgrade() {
                let state = handle.state();
                sync_media_from_ui(&ui, &state, &media);
            }
        }
    });
    ui.on_set_mic_test({
        let weak = ui.as_weak();
        let handle = Arc::clone(handle);
        let media = Arc::clone(media);
        move |active: bool| {
            let (mic_name, out_name) = if let Some(ui) = weak.upgrade() {
                let state = handle.state();
                sync_media_from_ui(&ui, &state, &media);
                let mic_idx = ui.get_mic_device_idx().max(0) as usize;
                let out_idx = ui.get_out_device_idx().max(0) as usize;
                let mic = ui
                    .get_mic_devices()
                    .row_data(mic_idx)
                    .map(|s| s.to_string())
                    .unwrap_or_default();
                let out = ui
                    .get_out_devices()
                    .row_data(out_idx)
                    .map(|s| s.to_string())
                    .unwrap_or_default();
                (mic, out)
            } else {
                (String::new(), String::new())
            };
            media.set_mic_test(active, mic_name, out_name);
        }
    });
    ui.on_demo_set_backup({
        let handle = Arc::clone(handle);
        move |enabled| {
            let command = Command::DemoSetBackup { enabled };
            if let Err(err) = handle.send(command) {
                tracing::warn!(error = %err, "demo-set-backup rejected");
            }
        }
    });
    ui.on_demo_simulate_incoming({
        let handle = Arc::clone(handle);
        move || {
            let command = Command::DemoSimulateIncoming;
            if let Err(err) = handle.send(command) {
                tracing::warn!(error = %err, "demo-simulate-incoming rejected");
            }
        }
    });
    ui.on_copy_text(|text: SharedString| {
        platform::copy_to_clipboard(text.as_str());
    });
}
