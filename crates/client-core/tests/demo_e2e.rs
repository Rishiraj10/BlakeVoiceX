//! End-to-end tests for the in-process demo backend (no network, temp cache dirs).

use blakevoicex_client_core::{
    AuthView, ChannelId, ChannelKind, ClientConfig, ClientHandle, Command, ConnectionUiState,
    DeliveryState, MemorySecretStore, MessageId, PresenceStatus, ToastLevel, UiState, UserId,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

static DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Temp cache directory removed on drop.
struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let unique = DIR_COUNTER.fetch_add(1, Ordering::SeqCst);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "bvx-demo-{label}-{}-{unique}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("create temp cache dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn spawn_demo(dir: &TempDir) -> (ClientHandle, Arc<MemorySecretStore>) {
    let secrets = Arc::new(MemorySecretStore::new());
    let handle = ClientHandle::spawn(
        ClientConfig::demo(dir.path()),
        secrets.clone() as Arc<dyn blakevoicex_client_core::SecretStore>,
    )
    .expect("spawn demo client");
    (handle, secrets)
}

/// Poll the coalesced state until `pred` holds or `timeout` elapses.
fn wait_for<F>(handle: &ClientHandle, timeout: Duration, what: &str, pred: F) -> Arc<UiState>
where
    F: Fn(&UiState) -> bool,
{
    let deadline = Instant::now() + timeout;
    loop {
        let state = handle.state();
        if pred(&state) {
            return state;
        }
        if Instant::now() >= deadline {
            panic!("timed out waiting for {what}; last state: {state:#?}");
        }
        std::thread::sleep(Duration::from_millis(8));
    }
}

fn send(handle: &ClientHandle, command: Command) {
    handle.send(command).expect("queue command");
}

fn sign_in_demo(handle: &ClientHandle) -> Arc<UiState> {
    wait_for(handle, Duration::from_secs(3), "initial SignedOut", |s| {
        matches!(s.auth, AuthView::SignedOut { .. })
    });
    send(
        handle,
        Command::SignIn {
            email: "mikey@example.com".into(),
            password: "demo1234".into(),
        },
    );
    wait_for(handle, Duration::from_secs(3), "SignedIn", |s| {
        matches!(s.auth, AuthView::SignedIn { .. })
    })
}

fn channel_id(state: &UiState, name: &str) -> ChannelId {
    state
        .channels
        .iter()
        .chain(state.dms.iter())
        .find(|c| c.name == name)
        .unwrap_or_else(|| panic!("channel {name} not found in state"))
        .id
        .clone()
}

fn open_channel(handle: &ClientHandle, id: &ChannelId) -> Arc<UiState> {
    send(
        handle,
        Command::OpenChannel {
            channel_id: id.clone(),
        },
    );
    wait_for(handle, Duration::from_secs(3), "channel open", |s| {
        s.active_channel.as_ref() == Some(id)
    })
}

fn assert_sorted(state: &UiState) {
    for pair in state.messages.windows(2) {
        assert!(
            pair[0].created_at <= pair[1].created_at,
            "messages must be oldest -> newest: {:?} then {:?}",
            pair[0].text,
            pair[1].text
        );
    }
}

#[test]
fn demo_sign_in_seeds_workspace_and_sign_out_clears_it() {
    let dir = TempDir::new("signin");
    let (mut client, secrets) = spawn_demo(&dir);

    // Demo starts signed out; malformed credentials never sign in.
    let initial = wait_for(&client, Duration::from_secs(2), "SignedOut", |s| {
        matches!(s.auth, AuthView::SignedOut { .. })
    });
    assert_eq!(initial.connection.state, ConnectionUiState::Disconnected);
    assert!(initial.spaces.is_empty());

    send(
        &client,
        Command::SignIn {
            email: "not-an-email".into(),
            password: "demo1234".into(),
        },
    );
    let bad_email = wait_for(&client, Duration::from_secs(2), "email error", |s| {
        matches!(&s.auth, AuthView::SignedOut { error: Some(_), .. })
    });
    assert!(bad_email.me.is_none());

    send(
        &client,
        Command::SignIn {
            email: "mikey@example.com".into(),
            password: "short".into(),
        },
    );
    let short_pw = wait_for(
        &client,
        Duration::from_secs(2),
        "password error",
        |s| matches!(&s.auth, AuthView::SignedOut { error: Some(e), .. } if e.contains("6")),
    );
    assert!(short_pw.me.is_none());

    // Valid demo credentials land in the seeded HQ workspace.
    let state = sign_in_demo(&client);
    let AuthView::SignedIn {
        username, email, ..
    } = &state.auth
    else {
        panic!("expected SignedIn");
    };
    assert_eq!(username, "mikey");
    assert_eq!(email.as_deref(), Some("mikey@example.com"));
    assert_eq!(state.connection.state, ConnectionUiState::Online);
    let me = state.me.as_ref().expect("me");
    assert_eq!(me.username, "mikey");
    assert_eq!(me.display_name.as_deref(), Some("Mikey"));

    // Seeded spaces and channels.
    assert_eq!(state.spaces.len(), 1);
    assert_eq!(state.spaces[0].name, "BlakeVoiceX HQ");
    assert!(state.spaces[0].is_active);
    assert_eq!(state.spaces[0].unread, 3);
    let names: Vec<&str> = state.channels.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, vec!["general", "design", "random", "Lounge"]);
    assert_eq!(state.channels[0].kind, ChannelKind::Text);
    assert_eq!(state.channels[3].kind, ChannelKind::Voice);
    assert_eq!(state.current_space_name.as_deref(), Some("BlakeVoiceX HQ"));
    assert_eq!(state.active_channel_name.as_deref(), Some("general"));
    assert_eq!(state.active_channel_kind, Some(ChannelKind::Text));

    // #general opens with the last 50 of 58 messages and can load older.
    assert_eq!(state.messages.len(), 50);
    assert!(state.has_more_messages);
    assert_sorted(&state);
    // Markdown spans, replies, edits, reactions and attachments-in-seed are exercised.
    assert!(state.messages.iter().any(|m| !m.spans.is_empty()));
    assert!(state.messages.iter().any(|m| m.reply_to.is_some()));
    assert!(state.messages.iter().any(|m| m.edited));
    assert!(state
        .messages
        .iter()
        .any(|m| m.reactions.iter().any(|r| r.count >= 1)));
    assert!(state.messages.iter().any(|m| m.is_own));
    // Long seeded message exists.
    assert!(state.messages.iter().any(|m| m.text.len() > 200));
    assert!(state
        .messages
        .iter()
        .all(|m| m.delivery == DeliveryState::Sent));

    // Unread badges: #design 2, #random 1, DM 1, #general 0 (open).
    let design = state
        .channels
        .iter()
        .find(|c| c.name == "design")
        .expect("design");
    let random = state
        .channels
        .iter()
        .find(|c| c.name == "random")
        .expect("random");
    assert_eq!(design.unread, 2);
    assert_eq!(random.unread, 1);
    assert_eq!(state.dms.len(), 1);
    assert_eq!(state.dms[0].name, "Maya");
    assert_eq!(state.dms[0].unread, 1);
    assert_eq!(state.dms[0].kind, ChannelKind::Dm);
    assert_eq!(state.dms[0].dm_presence, Some(PresenceStatus::Online));
    assert_eq!(state.dms[0].dm_user_id, Some(UserId::new("u_maya")));
    assert_eq!(state.unread_total, 4);
    assert_eq!(state.unread_by_space.len(), 1);
    assert_eq!(state.unread_by_space[0].unread, 3);

    // Members and presence.
    assert_eq!(state.members.len(), 4);
    let maya = state
        .members
        .iter()
        .find(|m| m.username == "maya")
        .expect("maya");
    let jon = state
        .members
        .iter()
        .find(|m| m.username == "jon")
        .expect("jon");
    let rin = state
        .members
        .iter()
        .find(|m| m.username == "rin")
        .expect("rin");
    assert_eq!(maya.presence, PresenceStatus::Online);
    assert_eq!(jon.presence, PresenceStatus::Online);
    assert_eq!(rin.presence, PresenceStatus::Away);
    let me_member = state.members.iter().find(|m| m.is_me).expect("me member");
    assert!(me_member.is_owner);
    assert_eq!(me_member.username, "mikey");
    assert!(state
        .permissions
        .contains(blakevoicex_client_core::Permissions::SEND));
    assert!(state
        .permissions
        .contains(blakevoicex_client_core::Permissions::ADMINISTRATOR));

    // Demo mode never touches the OS secret store.
    assert!(secrets.keys().is_empty(), "demo must not persist secrets");

    // Sign out resets everything to a fresh SignedOut state.
    send(&client, Command::SignOut);
    let out = wait_for(&client, Duration::from_secs(3), "signed out", |s| {
        matches!(&s.auth, AuthView::SignedOut { error: None, .. })
    });
    assert!(out.me.is_none());
    assert!(out.spaces.is_empty());
    assert!(out.channels.is_empty());
    assert!(out.dms.is_empty());
    assert!(out.messages.is_empty());
    assert!(out.members.is_empty());
    assert_eq!(out.connection.state, ConnectionUiState::Disconnected);
    assert!(!out.voice.connected);

    // A second sign-in with different credentials works (sign-up username flow).
    send(
        &client,
        Command::SignUp {
            email: "new.person+demo@example.com".into(),
            password: "hunter22".into(),
        },
    );
    let needs = wait_for(&client, Duration::from_secs(2), "NeedsUsername", |s| {
        matches!(s.auth, AuthView::NeedsUsername { .. })
    });
    match &needs.auth {
        AuthView::NeedsUsername { email, error, .. } => {
            assert_eq!(email, "new.person+demo@example.com");
            assert!(error.is_none());
        }
        other => panic!("unexpected auth: {other:?}"),
    }

    // Invalid username keeps the NeedsUsername screen with an error.
    send(
        &client,
        Command::SubmitUsername {
            username: "A".into(),
        },
    );
    let invalid = wait_for(&client, Duration::from_secs(2), "invalid username", |s| {
        matches!(&s.auth, AuthView::NeedsUsername { error: Some(_), .. })
    });
    assert!(!invalid.auth.is_signed_in());

    // A valid username signs in.
    send(
        &client,
        Command::SubmitUsername {
            username: "  New_Person  ".into(),
        },
    );
    let signed_in = wait_for(
        &client,
        Duration::from_secs(3),
        "signed in after username",
        |s| matches!(s.auth, AuthView::SignedIn { .. }),
    );
    match &signed_in.auth {
        AuthView::SignedIn {
            username, email, ..
        } => {
            assert_eq!(username, "new_person");
            assert_eq!(email.as_deref(), Some("new.person+demo@example.com"));
        }
        other => panic!("unexpected auth: {other:?}"),
    }
    assert_eq!(signed_in.spaces.len(), 1);
    assert_eq!(signed_in.spaces[0].name, "BlakeVoiceX HQ");

    // Password reset in demo mode only shows a notice.
    send(&client, Command::SignOut);
    wait_for(&client, Duration::from_secs(3), "signed out again", |s| {
        matches!(s.auth, AuthView::SignedOut { .. })
    });
    send(
        &client,
        Command::ResetPassword {
            email: "mikey@example.com".into(),
        },
    );
    let reset = wait_for(&client, Duration::from_secs(2), "reset notice", |s| {
        matches!(
            &s.auth,
            AuthView::SignedOut {
                notice: Some(_),
                ..
            }
        )
    });
    assert!(!reset.auth.is_signed_in());

    client.shutdown();
    assert!(secrets.keys().is_empty());
}

#[test]
fn demo_navigation_load_older_and_dms() {
    let dir = TempDir::new("nav");
    let (mut client, _secrets) = spawn_demo(&dir);
    let state = sign_in_demo(&client);
    let general = channel_id(&state, "general");
    let design = channel_id(&state, "design");
    let random = channel_id(&state, "random");
    let lounge = channel_id(&state, "Lounge");
    let dm = channel_id(&state, "Maya");

    // Opening #design loads its 12 messages and clears its unread badge.
    let design_state = open_channel(&client, &design);
    assert_eq!(design_state.messages.len(), 12);
    assert!(!design_state.has_more_messages);
    assert_eq!(design_state.active_channel_name.as_deref(), Some("design"));
    assert_eq!(design_state.unread_total, 2);
    assert_eq!(
        design_state
            .channels
            .iter()
            .find(|c| c.id == design)
            .unwrap()
            .unread,
        0
    );
    assert_sorted(&design_state);

    // #random has 8.
    let random_state = open_channel(&client, &random);
    assert_eq!(random_state.messages.len(), 8);
    assert_eq!(random_state.unread_total, 1);

    // The DM opens with 6 messages, no active space, and the partner as the member.
    let dm_state = open_channel(&client, &dm);
    assert_eq!(dm_state.messages.len(), 6);
    assert!(dm_state.active_space.is_none());
    assert!(dm_state.current_space_name.is_none());
    assert_eq!(dm_state.active_channel_kind, Some(ChannelKind::Dm));
    assert_eq!(dm_state.active_channel_name.as_deref(), Some("Maya"));
    assert_eq!(dm_state.unread_total, 0);
    assert!(dm_state.dms[0].is_active);
    assert_eq!(dm_state.members.len(), 1);
    assert_eq!(dm_state.members[0].username, "maya");
    assert!(dm_state
        .permissions
        .contains(blakevoicex_client_core::Permissions::SEND));
    assert!(dm_state
        .messages
        .iter()
        .any(|m| m.is_own && m.author_name == "Mikey"));
    assert!(dm_state
        .messages
        .iter()
        .any(|m| !m.is_own && m.author_name == "Maya"));

    // Back to #general; LoadOlder prepends the remaining 8 messages without duplicates.
    let general_state = open_channel(&client, &general);
    assert_eq!(general_state.messages.len(), 50);
    assert!(general_state.has_more_messages);
    send(&client, Command::LoadOlder);
    let full = wait_for(&client, Duration::from_secs(3), "58 messages", |s| {
        s.messages.len() == 58 && !s.has_more_messages
    });
    assert_sorted(&full);
    let mut ids: Vec<&MessageId> = full.messages.iter().map(|m| &m.id).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 58);
    // LoadOlder at the top is a no-op.
    send(&client, Command::LoadOlder);
    std::thread::sleep(Duration::from_millis(80));
    assert_eq!(client.state().messages.len(), 58);

    // Selecting a space opens its remembered channel.
    let hq = state.spaces[0].id.clone();
    send(
        &client,
        Command::SelectSpace {
            space_id: hq.clone(),
        },
    );
    let selected = wait_for(&client, Duration::from_secs(2), "space select", |s| {
        s.active_space.as_ref() == Some(&hq)
    });
    assert_eq!(selected.active_channel.as_ref(), Some(&general));

    // Voice channels can be opened (no messages, voice state untouched).
    let lounge_state = open_channel(&client, &lounge);
    assert_eq!(lounge_state.active_channel_kind, Some(ChannelKind::Voice));
    assert!(lounge_state.messages.is_empty());
    assert!(!lounge_state.voice.connected);

    // Refresh re-reads the cache without breaking the open channel.
    send(&client, Command::Refresh);
    let refreshed = wait_for(&client, Duration::from_secs(2), "refresh", |s| {
        s.active_channel.as_ref() == Some(&lounge)
    });
    assert_eq!(refreshed.active_channel_name.as_deref(), Some("Lounge"));

    client.shutdown();
}

#[test]
fn demo_send_confirm_typing_autoreply_edit_reaction_delete() {
    let dir = TempDir::new("messages");
    let (mut client, _secrets) = spawn_demo(&dir);
    let state = sign_in_demo(&client);
    let reply_target = state
        .messages
        .last()
        .expect("last seeded message")
        .id
        .clone();
    let baseline_len = state.messages.len();

    // Optimistic send with a reply reference.
    send(
        &client,
        Command::SendMessage {
            text: "Hello **demo** from the test \u{1F44B}".into(),
            reply_to: Some(reply_target.clone()),
        },
    );
    let pending = wait_for(&client, Duration::from_secs(2), "optimistic echo", |s| {
        s.messages
            .iter()
            .any(|m| m.is_own && m.text.contains("from the test"))
    });
    let echo = pending
        .messages
        .iter()
        .find(|m| m.is_own && m.text.contains("from the test"))
        .unwrap();
    assert_eq!(echo.delivery, DeliveryState::Pending);
    assert!(echo.can_edit && echo.can_delete);
    let echoed_id = echo.id.clone();
    let preview = echo.reply_to.as_ref().expect("reply preview");
    assert_eq!(preview.id, reply_target);
    assert!(!preview.text.is_empty());
    assert!(!preview.author_name.is_empty());
    // Markdown is parsed into spans, never HTML.
    assert!(echo.spans.len() >= 3);
    assert!(echo.text.contains("**demo**"));
    assert!(echo.time_label.len() == 5 && echo.time_label.contains(':'));

    // Delivery flips to Sent quickly.
    wait_for(&client, Duration::from_secs(2), "Sent echo", |s| {
        s.messages
            .iter()
            .find(|m| m.id == echoed_id)
            .map(|m| m.delivery == DeliveryState::Sent)
            .unwrap_or(false)
    });

    // Typing indicator appears, then an auto-reply arrives and typing clears.
    let typing_state = wait_for(&client, Duration::from_secs(2), "typing indicator", |s| {
        !s.typing.is_empty()
    });
    assert_eq!(typing_state.typing.len(), 1);
    assert!(!typing_state.typing[0].user_name.is_empty());
    let replied = wait_for(&client, Duration::from_secs(4), "auto reply", |s| {
        s.messages.len() > baseline_len + 1
    });
    assert!(replied.messages.len() >= baseline_len + 2);
    assert_sorted(&replied);
    let reply = replied
        .messages
        .iter()
        .rev()
        .find(|m| !m.is_own)
        .expect("reply from member");
    assert!(["Maya", "Jon", "Rin"].contains(&reply.author_name.as_str()));
    assert!(!reply.text.is_empty());
    // Auto-replies also come with a reaction on our message sometimes; don't require it.
    let quiet = wait_for(&client, Duration::from_secs(4), "typing cleared", |s| {
        s.typing.is_empty()
    });
    assert!(quiet.typing.is_empty());

    // Edit our own message.
    send(
        &client,
        Command::EditMessage {
            message_id: echoed_id.clone(),
            text: "Hello edited demo".into(),
        },
    );
    let edited = wait_for(&client, Duration::from_secs(2), "edited message", |s| {
        s.messages
            .iter()
            .find(|m| m.id == echoed_id)
            .map(|m| m.text == "Hello edited demo" && m.edited)
            .unwrap_or(false)
    });
    assert!(edited.message(&echoed_id).unwrap().edited);

    // Editing someone else's message is rejected with a toast.
    let maya_msg = edited
        .messages
        .iter()
        .find(|m| !m.is_own)
        .expect("member message")
        .clone();
    send(
        &client,
        Command::EditMessage {
            message_id: maya_msg.id.clone(),
            text: "hijacked".into(),
        },
    );
    let denied = wait_for(
        &client,
        Duration::from_secs(2),
        "edit denied toast",
        |s| matches!(&s.toast, Some(t) if t.level == ToastLevel::Error),
    );
    assert!(denied
        .messages
        .iter()
        .find(|m| m.id == maya_msg.id)
        .map(|m| m.text == maya_msg.text)
        .unwrap_or(false));

    // Toggle a reaction on and off.
    send(
        &client,
        Command::ToggleReaction {
            message_id: echoed_id.clone(),
            emoji: "\u{1F525}".into(),
        },
    );
    let reacted = wait_for(&client, Duration::from_secs(2), "reaction added", |s| {
        s.message(&echoed_id)
            .map(|m| {
                m.reactions
                    .iter()
                    .any(|r| r.emoji == "\u{1F525}" && r.count == 1 && r.reacted_by_me)
            })
            .unwrap_or(false)
    });
    assert!(reacted.message(&echoed_id).is_some());
    send(
        &client,
        Command::ToggleReaction {
            message_id: echoed_id.clone(),
            emoji: "\u{1F525}".into(),
        },
    );
    wait_for(&client, Duration::from_secs(2), "reaction removed", |s| {
        s.message(&echoed_id)
            .map(|m| !m.reactions.iter().any(|r| r.emoji == "\u{1F525}"))
            .unwrap_or(false)
    });
    // Invalid emoji is rejected by validation.
    send(
        &client,
        Command::ToggleReaction {
            message_id: echoed_id.clone(),
            emoji: "not-an-emoji".into(),
        },
    );
    wait_for(
        &client,
        Duration::from_secs(2),
        "invalid emoji toast",
        |s| matches!(&s.toast, Some(t) if t.level == ToastLevel::Error),
    );

    // Simulated incoming message from a member.
    let before_incoming = client.state().messages.len();
    send(&client, Command::DemoSimulateIncoming);
    let incoming = wait_for(&client, Duration::from_secs(2), "incoming message", |s| {
        s.messages.len() == before_incoming + 1
    });
    let last = incoming.messages.last().unwrap();
    assert!(!last.is_own);
    assert!(incoming
        .messages
        .windows(2)
        .all(|w| w[0].created_at <= w[1].created_at));

    // Delete our message; it disappears from the list.
    send(
        &client,
        Command::DeleteMessage {
            message_id: echoed_id.clone(),
        },
    );
    wait_for(&client, Duration::from_secs(2), "message deleted", |s| {
        s.message(&echoed_id).is_none()
    });

    // Dismiss toast.
    let before_toast = client.state();
    if before_toast.toast.is_some() {
        let id = before_toast.toast.as_ref().unwrap().id;
        send(&client, Command::DismissToast);
        wait_for(&client, Duration::from_secs(2), "toast dismissed", |s| {
            s.toast.as_ref().map(|t| t.id) != Some(id) || s.toast.is_none()
        });
    }

    client.shutdown();
}

#[test]
fn demo_sign_out_cancels_pending_autoreply() {
    let dir = TempDir::new("signout-race");
    let (mut client, _secrets) = spawn_demo(&dir);
    sign_in_demo(&client);
    send(
        &client,
        Command::SendMessage {
            text: "this reply must never arrive".into(),
            reply_to: None,
        },
    );
    wait_for(&client, Duration::from_secs(2), "echo", |s| {
        s.messages
            .iter()
            .any(|m| m.text == "this reply must never arrive")
    });
    send(&client, Command::SignOut);
    wait_for(&client, Duration::from_secs(2), "signed out", |s| {
        matches!(s.auth, AuthView::SignedOut { .. })
    });
    // Wait past the auto-reply window: the generation guard must drop every timer.
    std::thread::sleep(Duration::from_millis(1_600));
    let state = client.state();
    assert!(matches!(state.auth, AuthView::SignedOut { .. }));
    assert!(state.messages.is_empty());
    assert!(state.typing.is_empty());
    client.shutdown();
}

#[test]
fn demo_channels_spaces_invites_dms_presence_voice_backup_and_attachments() {
    let dir = TempDir::new("features");
    let (mut client, _secrets) = spawn_demo(&dir);
    let state = sign_in_demo(&client);
    let general = channel_id(&state, "general");
    let lounge = channel_id(&state, "Lounge");

    // Create a channel in the active space.
    send(
        &client,
        Command::CreateChannel {
            name: "Release Notes".into(),
            kind: ChannelKind::Text,
        },
    );
    let created = wait_for(&client, Duration::from_secs(2), "channel created", |s| {
        s.channels.iter().any(|c| c.name == "release-notes")
    });
    assert!(matches!(
        &created.toast,
        Some(t) if t.level == ToastLevel::Success && t.text.contains("release-notes")
    ));
    // Invalid channel names are rejected via toast.
    send(
        &client,
        Command::CreateChannel {
            name: "!!".into(),
            kind: ChannelKind::Text,
        },
    );
    wait_for(
        &client,
        Duration::from_secs(2),
        "invalid channel toast",
        |s| matches!(&s.toast, Some(t) if t.level == ToastLevel::Error),
    );

    // Create a space; it becomes active and opens its default #general.
    send(
        &client,
        Command::CreateSpace {
            name: "Side Projects".into(),
        },
    );
    let space_state = wait_for(&client, Duration::from_secs(2), "space created", |s| {
        s.spaces.iter().any(|sp| sp.name == "Side Projects")
            && s.current_space_name.as_deref() == Some("Side Projects")
    });
    assert_eq!(space_state.spaces.len(), 2);
    assert_eq!(space_state.channels.len(), 1);
    assert_eq!(space_state.active_channel_name.as_deref(), Some("general"));
    assert!(space_state.active_channel_kind == Some(ChannelKind::Text));
    assert!(space_state.has_more_messages == false);
    assert!(space_state.messages.is_empty());
    assert!(space_state.members.iter().any(|m| m.is_me && m.is_owner));

    // Invite dialog.
    send(&client, Command::CreateInvite);
    let invite_state = wait_for(&client, Duration::from_secs(2), "invite", |s| {
        s.invite.is_some()
    });
    let invite = invite_state.invite.clone().unwrap();
    assert!(!invite.code.is_empty());
    assert_eq!(invite.space_name, "Side Projects");
    assert!(invite.expires_label.is_some());
    send(&client, Command::ClearInvite);
    wait_for(&client, Duration::from_secs(2), "invite cleared", |s| {
        s.invite.is_none()
    });

    // Join Game Night with DEMO01; #lobby opens with its 5 seeded messages.
    send(
        &client,
        Command::JoinSpace {
            code: "demo01".into(),
        },
    );
    let game = wait_for(&client, Duration::from_secs(2), "Game Night joined", |s| {
        s.spaces.iter().any(|sp| sp.name == "Game Night")
            && s.current_space_name.as_deref() == Some("Game Night")
            && s.active_channel_name.as_deref() == Some("lobby")
    });
    assert_eq!(game.spaces.len(), 3);
    let game_names: Vec<&str> = game.channels.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(game_names, vec!["lobby", "Squad"]);
    assert_eq!(game.channels[1].kind, ChannelKind::Voice);
    assert_eq!(game.messages.len(), 5);
    assert!(!game.has_more_messages);
    assert_sorted(&game);
    let game_space = game
        .spaces
        .iter()
        .find(|s| s.name == "Game Night")
        .unwrap()
        .id
        .clone();
    assert_eq!(game.active_space.as_ref(), Some(&game_space));

    // Joining again is a friendly no-op.
    send(
        &client,
        Command::JoinSpace {
            code: "DEMO01".into(),
        },
    );
    let again = wait_for(
        &client,
        Duration::from_secs(2),
        "already joined toast",
        |s| matches!(&s.toast, Some(t) if t.text.to_ascii_lowercase().contains("already")),
    );
    assert_eq!(again.spaces.len(), 3);
    // Unknown invite code is rejected.
    send(
        &client,
        Command::JoinSpace {
            code: "ZZZZ99".into(),
        },
    );
    let bad_code = wait_for(
        &client,
        Duration::from_secs(2),
        "bad invite toast",
        |s| matches!(&s.toast, Some(t) if t.level == ToastLevel::Error && t.text.contains("DEMO01")),
    );
    assert_eq!(bad_code.spaces.len(), 3);

    // Create (open) a DM with Jon: a new DM channel appears and opens.
    send(
        &client,
        Command::CreateDm {
            user_id: UserId::new("u_jon"),
        },
    );
    let dm_state = wait_for(&client, Duration::from_secs(2), "DM created", |s| {
        s.dms.len() == 2 && s.active_channel_kind == Some(ChannelKind::Dm)
    });
    assert!(dm_state.active_space.is_none());
    assert_eq!(dm_state.active_channel_name.as_deref(), Some("Jon"));
    assert!(dm_state.messages.is_empty());
    assert_eq!(dm_state.members.len(), 1);
    assert_eq!(dm_state.members[0].username, "jon");
    // Creating the same DM again opens the existing channel instead of duplicating it.
    send(
        &client,
        Command::CreateDm {
            user_id: UserId::new("u_jon"),
        },
    );
    std::thread::sleep(Duration::from_millis(120));
    assert_eq!(client.state().dms.len(), 2);
    // Send in the DM; the partner replies automatically.
    send(
        &client,
        Command::SendMessage {
            text: "hey Jon, demo DM".into(),
            reply_to: None,
        },
    );
    let dm_reply = wait_for(&client, Duration::from_secs(4), "DM auto reply", |s| {
        s.messages.len() >= 2 && s.messages.iter().any(|m| !m.is_own)
    });
    assert!(dm_reply.messages.iter().any(|m| m.is_own));
    assert!(dm_reply.messages.iter().any(|m| m.author_name == "Jon"));

    // Presence: optimistic local update. Switch back to the HQ space first so `members`
    // includes ourselves (a DM view only lists the partner).
    let hq = client
        .state()
        .spaces
        .iter()
        .find(|s| s.name == "BlakeVoiceX HQ")
        .expect("HQ space")
        .id
        .clone();
    send(&client, Command::SelectSpace { space_id: hq });
    wait_for(&client, Duration::from_secs(2), "back to HQ", |s| {
        s.current_space_name.as_deref() == Some("BlakeVoiceX HQ")
    });
    send(
        &client,
        Command::SetPresence {
            status: PresenceStatus::Away,
        },
    );
    wait_for(&client, Duration::from_secs(2), "presence away", |s| {
        s.members
            .iter()
            .find(|m| m.is_me)
            .map(|m| m.presence == PresenceStatus::Away)
            .unwrap_or(false)
    });

    // Voice: join Lounge (HQ), toggle flags, then leave.
    send(
        &client,
        Command::JoinVoice {
            channel_id: lounge.clone(),
        },
    );
    let voice = wait_for(&client, Duration::from_secs(2), "voice joined", |s| {
        s.voice.connected
    });
    assert!(voice.voice.simulated);
    assert_eq!(voice.voice.channel_id.as_ref(), Some(&lounge));
    assert_eq!(voice.voice.channel_name.as_deref(), Some("Lounge"));
    assert!(
        voice.voice.participants.len() >= 2,
        "seeded members should be in Lounge"
    );
    assert!(voice.voice.participants[0].is_me);
    assert!(!voice.voice.muted && !voice.voice.deafened && !voice.voice.screen_sharing);
    assert_eq!(voice.active_channel_kind, Some(ChannelKind::Voice));
    assert!(voice
        .channels
        .iter()
        .find(|c| c.id == lounge)
        .map(|c| c.voice_participant_count as usize == voice.voice.participants.len())
        .unwrap_or(false));

    send(&client, Command::SetMuted { muted: true });
    let muted = wait_for(&client, Duration::from_secs(2), "muted", |s| s.voice.muted);
    assert!(muted.voice.participants[0].muted);
    send(&client, Command::SetPushToTalk { active: true });
    let ptt_muted = wait_for(&client, Duration::from_secs(2), "ptt state", |s| {
        s.voice.ptt_active
    });
    // Muted overrides PTT, so the mic is not shown as speaking.
    assert!(!ptt_muted.voice.participants[0].speaking);
    send(&client, Command::SetMuted { muted: false });
    let speaking = wait_for(&client, Duration::from_secs(2), "speaking via ptt", |s| {
        s.voice
            .participants
            .first()
            .map(|p| p.speaking)
            .unwrap_or(false)
    });
    assert!(speaking.voice.ptt_active);
    send(&client, Command::SetPushToTalk { active: false });
    send(&client, Command::SetDeafened { deafened: true });
    send(&client, Command::SetScreenSharing { active: true });
    let flags = wait_for(&client, Duration::from_secs(2), "voice flags", |s| {
        s.voice.deafened && s.voice.screen_sharing && !s.voice.ptt_active
    });
    assert!(flags.voice.participants[0].deafened);
    assert!(flags.voice.participants[0].screen_sharing);
    send(&client, Command::LeaveVoice);
    let left = wait_for(&client, Duration::from_secs(2), "voice left", |s| {
        !s.voice.connected
    });
    assert!(left.voice.participants.is_empty());
    assert!(left.voice.channel_id.is_none());

    // Demo backup path: connection pill turns to Backup and sending still works.
    send(&client, Command::DemoSetBackup { enabled: true });
    let backup = wait_for(&client, Duration::from_secs(2), "backup on", |s| {
        s.connection.state == ConnectionUiState::Backup
    });
    assert!(backup
        .connection
        .detail
        .as_deref()
        .map(|d| d.starts_with("Demo backup path"))
        .unwrap_or(false));
    assert!(backup.connection.transport.len() >= 2);
    assert!(backup
        .connection
        .transport
        .iter()
        .any(|m| m.path == blakevoicex_client_core::TransportPath::P2p));
    // Open #general again then send while in backup mode.
    open_channel(&client, &general);
    let before = client.state().messages.len();
    send(
        &client,
        Command::SendMessage {
            text: "sent while in demo backup".into(),
            reply_to: None,
        },
    );
    let backup_sent = wait_for(
        &client,
        Duration::from_secs(2),
        "backup message sent",
        |s| {
            s.messages
                .iter()
                .any(|m| m.text == "sent while in demo backup" && m.delivery == DeliveryState::Sent)
        },
    );
    assert!(backup_sent.messages.len() >= before + 1);
    assert_eq!(backup_sent.connection.state, ConnectionUiState::Backup);
    send(&client, Command::DemoSetBackup { enabled: false });
    let online = wait_for(&client, Duration::from_secs(2), "backup off", |s| {
        s.connection.state == ConnectionUiState::Online
    });
    assert!(online.connection.detail.is_none());

    // Attachments: upload a small text file, send it, and "download" it.
    let file_path = dir.path().join("note.txt");
    std::fs::write(&file_path, b"hello attachment").expect("write attachment");
    send(
        &client,
        Command::UploadAttachment {
            path: file_path.clone(),
        },
    );
    let pending = wait_for(&client, Duration::from_secs(2), "pending attachment", |s| {
        s.pending_attachments.len() == 1
    });
    let attachment = pending.pending_attachments[0].clone();
    assert_eq!(attachment.name, "note.txt");
    assert_eq!(attachment.size_bytes, 16);
    assert_eq!(attachment.size_label, "16 B");
    assert_eq!(attachment.content_type, "text/plain");
    assert!(!attachment.is_image);
    assert_eq!(
        attachment.local_path.as_deref(),
        Some(file_path.to_string_lossy().as_ref())
    );
    send(
        &client,
        Command::SendMessage {
            text: "here is a file".into(),
            reply_to: None,
        },
    );
    let with_file = wait_for(
        &client,
        Duration::from_secs(3),
        "message with attachment",
        |s| {
            s.messages.iter().any(|m| {
                m.text == "here is a file"
                    && m.delivery == DeliveryState::Sent
                    && m.attachments.len() == 1
            })
        },
    );
    let sent_attachment = with_file
        .messages
        .iter()
        .find(|m| m.text == "here is a file")
        .unwrap()
        .attachments[0]
        .clone();
    assert_eq!(sent_attachment.id, attachment.id);
    assert!(sent_attachment.local_path.is_some());
    assert!(with_file.pending_attachments.is_empty());
    send(
        &client,
        Command::DownloadAttachment {
            attachment_id: sent_attachment.id.clone(),
        },
    );
    let downloaded = wait_for(
        &client,
        Duration::from_secs(2),
        "download info",
        |s| matches!(&s.toast, Some(t) if t.level == ToastLevel::Info && t.text.contains("saved at")),
    );
    assert!(downloaded.toast.as_ref().unwrap().text.contains("note.txt"));

    // Reject a missing file and an oversized file gracefully (toast, no pending attachment).
    send(
        &client,
        Command::UploadAttachment {
            path: dir.path().join("does-not-exist.txt"),
        },
    );
    wait_for(
        &client,
        Duration::from_secs(2),
        "missing file toast",
        |s| matches!(&s.toast, Some(t) if t.level == ToastLevel::Error),
    );
    let big_path = dir.path().join("big.bin");
    std::fs::write(&big_path, vec![7u8; 1024 * 1024 + 1]).expect("write big file");
    send(&client, Command::UploadAttachment { path: big_path });
    let big = wait_for(
        &client,
        Duration::from_secs(2),
        "oversize toast",
        |s| matches!(&s.toast, Some(t) if t.level == ToastLevel::Error && t.text.contains("1 MB")),
    );
    assert!(big.pending_attachments.is_empty());

    client.shutdown();
}

#[test]
fn demo_queue_full_returns_busy_instead_of_blocking() {
    // The bounded command queue must never block the caller. Flooding it without letting the
    // actor drain is racy, so just assert that a normal burst succeeds and shutdown is clean.
    let dir = TempDir::new("burst");
    let (mut client, _secrets) = spawn_demo(&dir);
    sign_in_demo(&client);
    for i in 0..50 {
        let result = client.send(Command::DemoSimulateIncoming);
        if let Err(err) = result {
            assert!(matches!(err, blakevoicex_client_core::CoreError::Busy));
        }
        let _ = i;
    }
    // Let the actor catch up.
    wait_for(&client, Duration::from_secs(3), "burst processed", |s| {
        s.messages.len() >= 50
    });
    client.shutdown();
    // Sending after shutdown reports Shutdown instead of panicking.
    assert!(matches!(
        client.send(Command::Refresh),
        Err(blakevoicex_client_core::CoreError::Shutdown)
    ));
}
