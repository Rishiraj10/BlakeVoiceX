//! REST route dispatch and handlers for the global hub.
//!
//! Every REST endpoint in `blakevoicex_protocol::rest` is implemented here. Errors are
//! returned as [`AppError`] and serialized as `ApiErrorBody` by the caller. Permissions are
//! always recomputed from SQLite with `compute_permissions` + channel overwrites.

use crate::auth::{INTERNAL_EMAIL_HEADER_NAME, INTERNAL_USER_HEADER_NAME};
use crate::db::{self, Db, VoiceSessionRow};
use crate::files;
use crate::http::{self, AppError};
use crate::hub::{Hub, WsAttachment};
use crate::ids::is_ulid;
use crate::util;
use crate::voice;
use blakevoicex_protocol::constants::{
    DEFAULT_MESSAGE_PAGE, LIVEKIT_ROOM_PREFIX, MAX_ATTACHMENTS_PER_MESSAGE, MAX_MESSAGES_PER_PAGE,
    MAX_SYNC_BATCH, PROTOCOL_VERSION,
};
use blakevoicex_protocol::models::{ChannelKind, PresenceStatus};
use blakevoicex_protocol::{
    normalize_channel_name, normalize_device_name, normalize_invite_code, normalize_message_text,
    normalize_role_name, normalize_space_name, normalize_username, validate_emoji,
    validate_public_key, validate_signature, AddFriendRequest, Attachment, BanEntry,
    BanUserRequest, BlockUserRequest, Channel, CreateChannelRequest, CreateDmRequest,
    CreateInviteRequest, CreateMessageRequest, CreateRoleRequest, CreateSpaceRequest,
    CreateSpaceResponse, Device, EditMessageRequest, ErrorCode, ExportBundle, FriendsResponse,
    HealthResponse, Invite, JoinSpaceRequest, JoinSpaceResponse, MarkReadRequest, Member, Message,
    MessageId, MessagePage, Permissions, Presence, ProtocolError, ReactionRequest, ReadState, Role,
    ServerEvent, SessionRequest, SessionResponse, SetMemberRoleRequest, SetOverwriteRequest,
    Snapshot, Space, SyncRejection, SyncRequest, SyncResponse, UpdateRoleRequest, UsageReport,
    UsageSummary, User, VoiceSelfState, VoiceTokenResponse,
};
use serde_json::json;
use std::collections::{BTreeSet, HashMap, HashSet};
use worker::{console_error, Method, Request, Response};

/// Identity established by the Worker edge and forwarded in internal headers.
#[derive(Clone, Debug)]
pub struct Caller {
    pub user_id: String,
    pub email: Option<String>,
}

impl Caller {
    pub fn from_request(req: &Request) -> Result<Self, AppError> {
        let user_id = http::header(req, INTERNAL_USER_HEADER_NAME)
            .ok_or_else(|| AppError::unauthorized("authentication is required"))?;
        if user_id.trim().is_empty() {
            return Err(AppError::unauthorized("authentication is required"));
        }
        Ok(Self {
            user_id,
            email: http::header(req, INTERNAL_EMAIL_HEADER_NAME),
        })
    }
}

fn validation_error(err: ProtocolError) -> AppError {
    match err {
        ProtocolError::Validation(message) => AppError::validation(message),
        other => AppError::internal(other.to_string()),
    }
}

fn username_error(err: ProtocolError) -> AppError {
    match err {
        ProtocolError::Validation(message) => {
            AppError::new(400, ErrorCode::UsernameInvalid, message)
        }
        other => AppError::internal(other.to_string()),
    }
}

fn method_not_allowed() -> AppError {
    AppError::new(
        405,
        ErrorCode::BadRequest,
        "method not allowed for this route",
    )
}

fn not_found_route() -> AppError {
    AppError::not_found("route not found")
}

fn health_response() -> Result<Response, AppError> {
    http::json_response(
        200,
        &HealthResponse {
            ok: true,
            protocol_version: PROTOCOL_VERSION,
        },
    )
}

/// Top-level Durable Object request entry.
pub async fn handle(hub: &Hub, req: &mut Request) -> Result<Response, AppError> {
    let method = req.method();
    let raw_segments = http::path_segments(req)?;
    let segments: Vec<&str> = raw_segments.iter().map(String::as_str).collect();
    let path = segments.as_slice();

    if method == Method::Options {
        return http::empty_response(204);
    }
    if path == ["v1", "health"] {
        return if method == Method::Get {
            health_response()
        } else {
            Err(method_not_allowed())
        };
    }
    if path == ["v1", "voice", "webhook"] {
        return if method == Method::Post {
            handle_voice_webhook(hub, req).await
        } else {
            Err(method_not_allowed())
        };
    }
    if path.first().copied() != Some("v1") {
        return Err(not_found_route());
    }

    // Version negotiation happens before upgrade (or other work) so 426 is reliable.
    http::check_protocol_version(req)?;

    let caller = Caller::from_request(req)?;
    let db = hub.db();
    hub.account_request(&db)?;
    if let Err(err) = hub.evaluate_quota(&db) {
        console_error!("quota evaluation before dispatch failed: {err:?}");
    }

    let result = dispatch(hub, req, &caller, method, path).await;

    // Re-evaluate after the handler so request/write/voice/download counters cross thresholds
    // immediately. Evaluation failures never hide the handler's response.
    let post_db = hub.db();
    if let Err(err) = hub.evaluate_quota(&post_db) {
        console_error!("quota evaluation after dispatch failed: {err:?}");
    }
    result
}

async fn dispatch(
    hub: &Hub,
    req: &mut Request,
    caller: &Caller,
    method: Method,
    path: &[&str],
) -> Result<Response, AppError> {
    match path {
        ["v1", "session"] if method == Method::Post => create_session(hub, req, caller).await,
        ["v1", "spaces"] if method == Method::Post => create_space(hub, req, caller).await,
        ["v1", "spaces", "join"] if method == Method::Post => join_space(hub, req, caller).await,
        ["v1", "spaces", space_id, "channels"] if method == Method::Post => {
            create_channel(hub, req, caller, space_id).await
        }
        ["v1", "spaces", space_id, "invites"] if method == Method::Post => {
            create_invite(hub, req, caller, space_id).await
        }
        ["v1", "spaces", space_id, "members", user_id] if method == Method::Patch => {
            set_member_role(hub, req, caller, space_id, user_id).await
        }
        ["v1", "spaces", space_id, "members", user_id] if method == Method::Delete => {
            kick_member(hub, caller, space_id, user_id).await
        }
        ["v1", "spaces", space_id, "bans"] if method == Method::Post => {
            ban_user(hub, req, caller, space_id).await
        }
        ["v1", "spaces", space_id, "bans", user_id] if method == Method::Delete => {
            unban_user(hub, caller, space_id, user_id).await
        }
        ["v1", "spaces", space_id, "roles"] if method == Method::Post => {
            create_role(hub, req, caller, space_id).await
        }
        ["v1", "spaces", space_id, "export"] if method == Method::Get => {
            export_space(hub, caller, space_id).await
        }
        ["v1", "roles", role_id] if method == Method::Patch => {
            update_role(hub, req, caller, role_id).await
        }
        ["v1", "roles", role_id] if method == Method::Delete => {
            delete_role(hub, caller, role_id).await
        }
        ["v1", "channels", channel_id, "overwrites"] if method == Method::Put => {
            put_overwrite(hub, req, caller, channel_id).await
        }
        ["v1", "channels", channel_id, "overwrites", kind, target_id]
            if method == Method::Delete =>
        {
            delete_overwrite(hub, caller, channel_id, kind, target_id).await
        }
        ["v1", "dms"] if method == Method::Post => create_dm(hub, req, caller).await,
        ["v1", "friends"] if method == Method::Get => list_friends(hub, caller).await,
        ["v1", "friends"] if method == Method::Post => add_friend(hub, req, caller).await,
        ["v1", "friends", user_id] if method == Method::Delete => {
            remove_friend(hub, caller, user_id).await
        }
        ["v1", "blocks"] if method == Method::Post => block_user(hub, req, caller).await,
        ["v1", "blocks", user_id] if method == Method::Delete => {
            unblock_user(hub, caller, user_id).await
        }
        ["v1", "channels", channel_id, "messages"] if method == Method::Get => {
            list_messages(hub, req, caller, channel_id).await
        }
        ["v1", "channels", channel_id, "messages"] if method == Method::Post => {
            post_message(hub, req, caller, channel_id).await
        }
        ["v1", "messages", message_id] if method == Method::Patch => {
            edit_message(hub, req, caller, message_id).await
        }
        ["v1", "messages", message_id] if method == Method::Delete => {
            delete_message(hub, caller, message_id).await
        }
        ["v1", "messages", message_id, "reactions"] if method == Method::Post => {
            add_reaction(hub, req, caller, message_id).await
        }
        ["v1", "messages", message_id, "reactions", emoji] if method == Method::Delete => {
            remove_reaction(hub, caller, message_id, emoji).await
        }
        ["v1", "channels", channel_id, "read"] if method == Method::Put => {
            mark_read(hub, req, caller, channel_id).await
        }
        ["v1", "channels", channel_id, "typing"] if method == Method::Post => {
            send_typing(hub, caller, channel_id).await
        }
        ["v1", "sync"] if method == Method::Post => sync_messages(hub, req, caller).await,
        ["v1", "channels", channel_id, "files"] if method == Method::Post => {
            upload_file(hub, req, caller, channel_id).await
        }
        ["v1", "attachments", attachment_id] if method == Method::Get => {
            download_attachment(hub, caller, attachment_id).await
        }
        ["v1", "channels", channel_id, "voice"] if method == Method::Post => {
            join_voice(hub, caller, channel_id).await
        }
        ["v1", "channels", channel_id, "voice"] if method == Method::Patch => {
            update_voice(hub, req, caller, channel_id).await
        }
        ["v1", "channels", channel_id, "voice"] if method == Method::Delete => {
            leave_voice(hub, caller, channel_id).await
        }
        ["v1", "usage", "report"] if method == Method::Post => report_usage(hub, req, caller).await,
        ["v1", "usage"] if method == Method::Get => get_usage(hub, caller).await,
        ["v1", "gateway"] if method == Method::Get => hub.handle_gateway(req, caller).await,
        _ => {
            // If the path is known but the verb is not, report 405 rather than a misleading 404.
            if is_known_path(path) {
                Err(method_not_allowed())
            } else {
                Err(not_found_route())
            }
        }
    }
}

fn is_known_path(path: &[&str]) -> bool {
    matches!(
        path,
        ["v1", "session"]
            | ["v1", "spaces"]
            | ["v1", "spaces", "join"]
            | ["v1", "spaces", _, "channels"]
            | ["v1", "spaces", _, "invites"]
            | ["v1", "spaces", _, "members", _]
            | ["v1", "spaces", _, "bans"]
            | ["v1", "spaces", _, "bans", _]
            | ["v1", "spaces", _, "roles"]
            | ["v1", "spaces", _, "export"]
            | ["v1", "roles", _]
            | ["v1", "channels", _, "overwrites"]
            | ["v1", "channels", _, "overwrites", _, _]
            | ["v1", "dms"]
            | ["v1", "friends"]
            | ["v1", "friends", _]
            | ["v1", "blocks"]
            | ["v1", "blocks", _]
            | ["v1", "channels", _, "messages"]
            | ["v1", "messages", _]
            | ["v1", "messages", _, "reactions"]
            | ["v1", "messages", _, "reactions", _]
            | ["v1", "channels", _, "read"]
            | ["v1", "channels", _, "typing"]
            | ["v1", "sync"]
            | ["v1", "channels", _, "files"]
            | ["v1", "attachments", _]
            | ["v1", "channels", _, "voice"]
            | ["v1", "usage", "report"]
            | ["v1", "usage"]
            | ["v1", "gateway"]
    )
}

// ---- permission helpers ---------------------------------------------------

fn load_channel(db: &Db, channel_id: &str) -> Result<Channel, AppError> {
    db.channel_by_id(channel_id)?
        .ok_or_else(|| AppError::not_found("channel not found"))
}

fn require_channel_permission(
    db: &Db,
    channel: &Channel,
    user_id: &str,
    required: Permissions,
    label: &str,
) -> Result<Permissions, AppError> {
    let Some(perms) = db.channel_permissions(channel, user_id)? else {
        // Non-members (and non-participants in DMs) get NotFound to avoid leaking channels.
        return Err(AppError::not_found("channel not found"));
    };
    if !perms.contains(required) {
        return Err(AppError::forbidden(format!(
            "missing required channel permission: {label}"
        )));
    }
    Ok(perms)
}

fn ensure_text_channel(channel: &Channel) -> Result<(), AppError> {
    if channel.kind.is_text() {
        Ok(())
    } else {
        Err(AppError::validation(
            "this endpoint requires a text or DM channel",
        ))
    }
}

fn ensure_voice_channel(channel: &Channel) -> Result<(), AppError> {
    if channel.kind == ChannelKind::Voice {
        Ok(())
    } else {
        Err(AppError::validation(
            "this endpoint requires a voice channel",
        ))
    }
}

fn require_space_member(
    db: &Db,
    space_id: &str,
    user_id: &str,
) -> Result<(Space, Member, Permissions), AppError> {
    let space = db
        .space_by_id(space_id)?
        .ok_or_else(|| AppError::not_found("space not found"))?;
    let Some(member) = db.member(space_id, user_id)? else {
        return Err(AppError::not_found("space not found"));
    };
    let perms = db
        .space_permissions(&space, user_id)?
        .unwrap_or(Permissions::NONE);
    Ok((space, member, perms))
}

fn require_space_permission(
    db: &Db,
    space_id: &str,
    user_id: &str,
    required: Permissions,
    label: &str,
) -> Result<(Space, Member, Permissions), AppError> {
    let (space, member, perms) = require_space_member(db, space_id, user_id)?;
    if !perms.contains(required) {
        return Err(AppError::forbidden(format!(
            "missing required space permission: {label}"
        )));
    }
    Ok((space, member, perms))
}

fn require_profile(db: &Db, user_id: &str) -> Result<User, AppError> {
    db.user_by_id(user_id)?
        .map(|row| row.to_model())
        .ok_or_else(|| {
            AppError::not_found("profile not found; create it with POST /v1/session first")
        })
}

// ---- snapshots ------------------------------------------------------------

/// Build a fresh snapshot for `user_id`, including only channels they can currently VIEW.
/// Presence is derived from live WebSocket attachments and is intentionally approximate.
pub fn build_snapshot(hub: &Hub, db: &Db, user_id: &str) -> Result<Snapshot, AppError> {
    let user = require_profile(db, user_id)?;
    let spaces = db.spaces_for_user(user_id)?;

    let mut channels: Vec<Channel> = Vec::new();
    let mut members: Vec<Member> = Vec::new();
    let mut roles: Vec<Role> = Vec::new();
    let mut referenced: BTreeSet<String> = BTreeSet::new();
    referenced.insert(user_id.to_owned());

    for space in &spaces {
        referenced.insert(space.owner_id.as_str().to_owned());
        for channel in db.channels_for_space(space.id.as_str())? {
            if let Some(perms) = db.channel_permissions(&channel, user_id)? {
                if perms.contains(Permissions::VIEW) {
                    channels.push(channel);
                }
            }
        }
        for member in db.members_for_space(space.id.as_str())? {
            referenced.insert(member.user_id.as_str().to_owned());
            members.push(member);
        }
        roles.extend(db.roles_for_space(space.id.as_str())?);
    }

    for channel in db.dm_channels_for_user(user_id)? {
        for dm_user in db.dm_member_ids(channel.id.as_str())? {
            referenced.insert(dm_user);
        }
        channels.push(channel);
    }

    for friend_id in db.friend_ids_for_user(user_id)? {
        referenced.insert(friend_id);
    }

    let all_users = db.users_all()?;
    let users: Vec<User> = all_users
        .into_iter()
        .filter(|u| referenced.contains(u.id.as_str()))
        .collect();

    let mut devices: Vec<Device> = Vec::new();
    let mut presence: Vec<blakevoicex_protocol::Presence> = Vec::new();

    // Collect currently connected user ids from hibernatable socket attachments.
    let mut online: HashSet<String> = HashSet::new();
    for ws in hub.state.get_websockets() {
        if let Ok(Some(att)) = ws.deserialize_attachment::<WsAttachment>() {
            online.insert(att.user_id);
        }
    }
    online.insert(user_id.to_owned());

    // Device public keys are shared for every referenced user so clients can verify
    // Ed25519 signatures on P2P-synced messages from other members.
    for uid in &referenced {
        for device in db.devices_for_user(uid)? {
            devices.push(device.to_model());
        }
    }
    for u in &users {
        presence.push(blakevoicex_protocol::Presence {
            user_id: u.id.clone(),
            status: if online.contains(u.id.as_str()) {
                PresenceStatus::Online
            } else {
                PresenceStatus::Offline
            },
            last_seen_at: None,
        });
    }

    let read_states = db.read_states_for_user(user_id)?;

    let mut voice_states = Vec::new();
    for channel in &channels {
        if channel.kind == ChannelKind::Voice {
            let state = db.voice_state_for_channel(channel.id.as_str())?;
            if !state.participants.is_empty() {
                voice_states.push(state);
            }
        }
    }

    let transport = db::transport_modes_from_json(db.get_meta("transport_modes")?.as_deref());

    Ok(Snapshot {
        user,
        spaces,
        channels,
        members,
        roles,
        users,
        devices,
        read_states,
        presence,
        voice_states,
        transport,
    })
}

// ---- usage / export -------------------------------------------------------

fn build_usage_summary(db: &Db) -> Result<UsageSummary, AppError> {
    Ok(UsageSummary {
        daily: db.usage_rows(30)?,
        limits: blakevoicex_protocol::QuotaLimits::default(),
        transport_modes: db::transport_modes_from_json(db.get_meta("transport_modes")?.as_deref()),
    })
}

async fn get_usage(hub: &Hub, _caller: &Caller) -> Result<Response, AppError> {
    let db = hub.db();
    let summary = build_usage_summary(&db)?;
    http::json_response(200, &summary)
}

async fn report_usage(
    hub: &Hub,
    req: &mut Request,
    _caller: &Caller,
) -> Result<Response, AppError> {
    let report: UsageReport = http::read_json(req).await?;
    let db = hub.db();
    hub.account_download_bytes(&db, report.download_bytes)?;
    // Evaluate now so the returned summary includes any voice switch caused by this report.
    hub.evaluate_quota(&db)?;
    let summary = build_usage_summary(&db)?;
    http::json_response(200, &summary)
}

async fn export_space(hub: &Hub, caller: &Caller, space_id: &str) -> Result<Response, AppError> {
    let db = hub.db();
    let space = db
        .space_by_id(space_id)?
        .ok_or_else(|| AppError::not_found("space not found"))?;
    if space.owner_id.as_str() != caller.user_id {
        return Err(AppError::forbidden(
            "only the space owner can export this space",
        ));
    }
    let channels = db.channels_for_space(space_id)?;
    let members = db.members_for_space(space_id)?;
    let roles = db.roles_for_space(space_id)?;
    let messages = db.all_messages_for_space(space_id)?;
    let bans = db.bans_for_space(space_id)?;

    let referenced: HashSet<String> = members
        .iter()
        .map(|m| m.user_id.as_str().to_owned())
        .chain(std::iter::once(space.owner_id.as_str().to_owned()))
        .collect();
    let users: Vec<User> = db
        .users_all()?
        .into_iter()
        .filter(|u| referenced.contains(u.id.as_str()))
        .collect();

    let mut read_states: Vec<ReadState> = Vec::new();
    for channel in &channels {
        read_states.extend(db.read_states_for_channel(channel.id.as_str())?);
    }

    let bundle = ExportBundle {
        format_version: 1,
        exported_at: util::now_ms(),
        space,
        channels,
        members,
        roles,
        messages,
        users,
        bans,
        read_states,
    };
    http::json_response(200, &bundle)
}

// ---- P2P sync -------------------------------------------------------------

fn sync_message_matches(existing: &db::MessageRow, msg: &Message, normalized_text: &str) -> bool {
    existing.author_id == msg.author_id.as_str()
        && existing.channel_id == msg.channel_id.as_str()
        && existing.text == normalized_text
        && existing.created_at == msg.created_at
        && existing.reply_to.as_deref() == msg.reply_to.as_ref().map(|r| r.as_str())
        && existing.signature.as_deref() == msg.signature.as_deref()
}

async fn sync_messages(
    hub: &Hub,
    req: &mut Request,
    caller: &Caller,
) -> Result<Response, AppError> {
    let body: SyncRequest = http::read_json(req).await?;
    if body.messages.len() > MAX_SYNC_BATCH {
        return Err(AppError::validation(format!(
            "sync batch has {} messages; the maximum is {MAX_SYNC_BATCH}",
            body.messages.len()
        )));
    }
    require_profile(&hub.db(), &caller.user_id)?;
    let db = hub.db();

    // Accepted ids in this batch mapped to their channel. Reply targets may be messages that
    // already exist in SQLite or messages accepted earlier in this same batch.
    let mut accepted_in_channel: HashMap<String, String> = HashMap::new();
    let mut accepted: Vec<MessageId> = Vec::new();
    let mut rejected: Vec<SyncRejection> = Vec::new();

    for msg in body.messages {
        let mut reject = |id: &MessageId, reason: &str| {
            rejected.push(SyncRejection {
                id: id.clone(),
                reason: reason.to_owned(),
            });
        };

        // Own-author operations only.
        if msg.author_id.as_str() != caller.user_id {
            reject(
                &msg.id,
                "messages may only be authored by the authenticated user",
            );
            continue;
        }
        if !msg.id.is_valid_ulid() {
            reject(&msg.id, "message id must be a valid ULID");
            continue;
        }
        let Some(channel) = db.channel_by_id(msg.channel_id.as_str())? else {
            reject(&msg.id, "channel not found");
            continue;
        };
        if !channel.kind.is_text() {
            reject(&msg.id, "channel does not accept text messages");
            continue;
        }
        let Some(perms) = db.channel_permissions(&channel, &caller.user_id)? else {
            reject(&msg.id, "not a member of this channel");
            continue;
        };
        if !perms.contains(Permissions::VIEW.with(Permissions::SEND)) {
            reject(&msg.id, "missing VIEW or SEND permission in channel");
            continue;
        }
        let normalized = match normalize_message_text(&msg.text) {
            Ok(text) => text,
            Err(err) => {
                reject(&msg.id, &format!("invalid text: {err}"));
                continue;
            }
        };
        if normalized != msg.text {
            reject(&msg.id, "message text is not normalized");
            continue;
        }
        if let Some(reply) = &msg.reply_to {
            if !reply.is_valid_ulid() {
                reject(&msg.id, "reply_to must be a valid ULID");
                continue;
            }
            let reply_in_db = db
                .message_row_by_id(reply.as_str())?
                .map(|row| row.channel_id == channel.id.as_str())
                .unwrap_or(false);
            let reply_in_batch = accepted_in_channel.get(reply.as_str()).map(String::as_str)
                == Some(channel.id.as_str());
            if !reply_in_db && !reply_in_batch {
                reject(&msg.id, "reply_to target does not exist in this channel");
                continue;
            }
        }
        if let Some(signature) = &msg.signature {
            if let Err(err) = validate_signature(signature) {
                reject(&msg.id, &format!("invalid signature: {err}"));
                continue;
            }
        }
        if msg.created_at <= 0 {
            reject(
                &msg.id,
                "created_at must be a positive Unix-millisecond timestamp",
            );
            continue;
        }

        if let Some(existing) = db.message_row_by_id(msg.id.as_str())? {
            if sync_message_matches(&existing, &msg, &normalized) {
                // Identical retry: dedupe, accept again, no new event/row.
                if accepted_in_channel
                    .insert(msg.id.as_str().to_owned(), channel.id.as_str().to_owned())
                    .is_none()
                {
                    accepted.push(msg.id.clone());
                }
            } else {
                reject(&msg.id, "message id already exists with different content");
            }
            continue;
        }

        db.insert_message(
            msg.id.as_str(),
            channel.id.as_str(),
            caller.user_id.as_str(),
            &normalized,
            msg.reply_to.as_ref().map(|r| r.as_str()),
            msg.created_at,
            msg.signature.as_deref(),
        )?;
        let stored = db
            .message_by_id(msg.id.as_str())?
            .ok_or_else(|| AppError::internal("failed to reload synced message"))?;
        let event = ServerEvent::MessageCreatedOrUpdated {
            message: Box::new(stored.clone()),
        };
        hub.broadcast_channel_event(&db, channel.id.as_str(), event, None, true)?;
        if accepted_in_channel
            .insert(msg.id.as_str().to_owned(), channel.id.as_str().to_owned())
            .is_none()
        {
            accepted.push(msg.id.clone());
        }
    }

    http::json_response(200, &SyncResponse { accepted, rejected })
}

// ---- session / devices ----------------------------------------------------

async fn create_session(
    hub: &Hub,
    req: &mut Request,
    caller: &Caller,
) -> Result<Response, AppError> {
    let body: SessionRequest = http::read_json(req).await?;
    let device_name = normalize_device_name(&body.device.name).map_err(validation_error)?;
    validate_public_key(&body.device.public_key).map_err(validation_error)?;
    let public_key = body.device.public_key.trim().to_owned();

    let db = hub.db();
    let existing_user = db.user_by_id(&caller.user_id)?;
    let created = existing_user.is_none();
    let now = util::now_ms();

    // Validate everything before writing anything so a rejected first sign-in creates nothing.
    let new_username = if created {
        let raw = body
            .username
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                AppError::new(
                    400,
                    ErrorCode::UsernameRequired,
                    "a username is required on first sign-in",
                )
            })?;
        let username = normalize_username(raw).map_err(username_error)?;
        if db.user_by_username(&username)?.is_some() {
            return Err(AppError::conflict(
                ErrorCode::UsernameTaken,
                "that username is already taken",
            ));
        }
        Some(username)
    } else {
        // Ignored once the profile exists.
        None
    };

    let provided_device_id = body
        .device
        .device_id
        .as_ref()
        .map(|id| id.as_str().trim().to_owned())
        .filter(|id| !id.is_empty());
    if let Some(pid) = &provided_device_id {
        if pid.chars().count() > 128 || pid.chars().any(|c| c.is_control() || c.is_whitespace()) {
            return Err(AppError::validation("device id is invalid"));
        }
        if let Some(existing_device) = db.device_by_id(pid)? {
            if existing_device.user_id != caller.user_id {
                return Err(AppError::conflict(
                    ErrorCode::Conflict,
                    "that device id is registered to another user",
                ));
            }
        }
    }

    if let Some(username) = new_username {
        let user = User {
            id: caller.user_id.as_str().into(),
            username,
            display_name: None,
            created_at: now,
        };
        db.insert_user(&user, caller.email.as_deref())?;
    }

    match provided_device_id {
        Some(pid) if db.device_by_id(&pid)?.is_some() => {
            db.update_device(&pid, &public_key, &device_name, now)?;
        }
        provided => {
            let id = match provided {
                Some(pid) => pid,
                None => util::new_ulid()?,
            };
            let device = Device {
                id: id.into(),
                user_id: caller.user_id.as_str().into(),
                public_key,
                name: device_name,
                created_at: now,
                last_seen_at: Some(now),
            };
            db.insert_device(&device)?;
        }
    }

    let snapshot = build_snapshot(hub, &db, &caller.user_id)?;
    http::json_response(200, &SessionResponse { created, snapshot })
}

// ---- spaces, invites, roles, overwrites, DMs ------------------------------

async fn create_space(hub: &Hub, req: &mut Request, caller: &Caller) -> Result<Response, AppError> {
    let body: CreateSpaceRequest = http::read_json(req).await?;
    let name = normalize_space_name(&body.name).map_err(validation_error)?;
    let db = hub.db();
    require_profile(&db, &caller.user_id)?;

    let now = util::now_ms();
    let space = Space {
        id: util::new_ulid()?.into(),
        owner_id: caller.user_id.as_str().into(),
        name,
        created_at: now,
    };
    let default_role = Role {
        id: util::new_ulid()?.into(),
        space_id: space.id.clone(),
        name: "@everyone".to_owned(),
        permissions: Permissions::member_default(),
        position: 0,
        is_default: true,
    };
    let general = Channel {
        id: util::new_ulid()?.into(),
        space_id: Some(space.id.clone()),
        kind: ChannelKind::Text,
        name: "general".to_owned(),
        topic: None,
        position: 0,
        created_at: now,
    };
    let lounge = Channel {
        id: util::new_ulid()?.into(),
        space_id: Some(space.id.clone()),
        kind: ChannelKind::Voice,
        name: "lounge".to_owned(),
        topic: None,
        position: 1,
        created_at: now,
    };
    let member = Member {
        space_id: space.id.clone(),
        user_id: caller.user_id.as_str().into(),
        role_id: default_role.id.clone(),
        nickname: None,
        joined_at: now,
    };

    db.insert_space(&space)?;
    db.insert_role(&default_role)?;
    db.insert_channel(&general)?;
    db.insert_channel(&lounge)?;
    db.insert_member(&member)?;

    let channels = vec![general, lounge];
    http::json_response(
        201,
        &CreateSpaceResponse {
            space,
            channels,
            default_role,
            member,
        },
    )
}

async fn join_space(hub: &Hub, req: &mut Request, caller: &Caller) -> Result<Response, AppError> {
    let body: JoinSpaceRequest = http::read_json(req).await?;
    let code = normalize_invite_code(&body.code).map_err(validation_error)?;
    let db = hub.db();
    let now = util::now_ms();

    let invite = db
        .invite_by_code(&code)?
        .ok_or_else(|| AppError::not_found("invite code is invalid or has expired"))?;
    if let Some(expires_at) = invite.expires_at {
        if now >= expires_at {
            return Err(AppError::not_found("invite code is invalid or has expired"));
        }
    }
    let space = db
        .space_by_id(invite.space_id.as_str())?
        .ok_or_else(|| AppError::not_found("invite code is invalid or has expired"))?;
    if db.is_banned(space.id.as_str(), &caller.user_id)? {
        return Err(AppError::new(
            403,
            ErrorCode::Banned,
            "you are banned from this space",
        ));
    }
    if db.member(space.id.as_str(), &caller.user_id)?.is_some() {
        return Err(AppError::conflict(
            ErrorCode::AlreadyMember,
            "you are already a member of this space",
        ));
    }
    require_profile(&db, &caller.user_id)?;
    let default_role = match db.default_role_for_space(space.id.as_str())? {
        Some(role) => role,
        None => {
            let role = Role {
                id: util::new_ulid()?.into(),
                space_id: space.id.clone(),
                name: "@everyone".to_owned(),
                permissions: Permissions::member_default(),
                position: 0,
                is_default: true,
            };
            db.insert_role(&role)?;
            role
        }
    };

    let member = Member {
        space_id: space.id.clone(),
        user_id: caller.user_id.as_str().into(),
        role_id: default_role.id.clone(),
        nickname: None,
        joined_at: now,
    };
    db.insert_member(&member)?;

    // Notify existing space members so they see the newcomer immediately without manual refresh.
    let existing_ids: HashSet<String> = db
        .members_for_space(space.id.as_str())?
        .into_iter()
        .map(|m| m.user_id.into_inner())
        .filter(|id| id != &caller.user_id)
        .collect();
    if !existing_ids.is_empty() {
        let _ = hub.send_ephemeral(
            ServerEvent::ResyncRequired {
                reason: "member_joined".to_owned(),
            },
            |att| existing_ids.contains(&att.user_id),
        );
    }

    let mut channels = Vec::new();
    for channel in db.channels_for_space(space.id.as_str())? {
        if let Some(perms) = db.channel_permissions(&channel, &caller.user_id)? {
            if perms.contains(Permissions::VIEW) {
                channels.push(channel);
            }
        }
    }
    let members = db.members_for_space(space.id.as_str())?;
    let roles = db.roles_for_space(space.id.as_str())?;
    let referenced: HashSet<&str> = members.iter().map(|m| m.user_id.as_str()).collect();
    let users: Vec<User> = db
        .users_all()?
        .into_iter()
        .filter(|u| referenced.contains(u.id.as_str()))
        .collect();

    http::json_response(
        200,
        &JoinSpaceResponse {
            space,
            channels,
            members,
            roles,
            users,
        },
    )
}

async fn create_channel(
    hub: &Hub,
    req: &mut Request,
    caller: &Caller,
    space_id: &str,
) -> Result<Response, AppError> {
    let db = hub.db();
    require_space_permission(
        &db,
        space_id,
        &caller.user_id,
        Permissions::MANAGE_CHANNELS,
        "manage channels",
    )?;
    let body: CreateChannelRequest = http::read_json(req).await?;
    if !matches!(body.kind, ChannelKind::Text | ChannelKind::Voice) {
        return Err(AppError::validation(
            "channels can only be created as text or voice; DMs use POST /v1/dms",
        ));
    }
    let name = normalize_channel_name(&body.name).map_err(validation_error)?;
    let position = db.next_channel_position(space_id)?;
    let channel = Channel {
        id: util::new_ulid()?.into(),
        space_id: Some(space_id.into()),
        kind: body.kind,
        name,
        topic: None,
        position,
        created_at: util::now_ms(),
    };
    db.insert_channel(&channel)?;
    http::json_response(201, &channel)
}

async fn create_invite(
    hub: &Hub,
    req: &mut Request,
    caller: &Caller,
    space_id: &str,
) -> Result<Response, AppError> {
    const DEFAULT_INVITE_SECS: u64 = 7 * 24 * 60 * 60;
    const MAX_INVITE_SECS: u64 = 30 * 24 * 60 * 60;
    let db = hub.db();
    require_space_member(&db, space_id, &caller.user_id)?;
    let body: CreateInviteRequest = http::read_json(req).await?;
    let secs = match body.expires_in_secs {
        None => DEFAULT_INVITE_SECS,
        Some(0) => {
            return Err(AppError::validation(
                "expires_in_secs must be at least 1 second",
            ))
        }
        Some(secs) if secs > MAX_INVITE_SECS => {
            return Err(AppError::validation(format!(
                "expires_in_secs cannot exceed {MAX_INVITE_SECS} seconds (30 days)"
            )))
        }
        Some(secs) => secs,
    };
    let now = util::now_ms();
    let expires_at = now.saturating_add((secs as i64).saturating_mul(1000));

    let mut code = None;
    for _ in 0..8 {
        let candidate = util::new_invite_code()?;
        if db.invite_by_code(&candidate)?.is_none() {
            code = Some(candidate);
            break;
        }
    }
    let code = code.ok_or_else(|| AppError::internal("could not allocate a unique invite code"))?;
    let invite = Invite {
        code,
        space_id: space_id.into(),
        created_by: caller.user_id.as_str().into(),
        created_at: now,
        expires_at: Some(expires_at),
    };
    db.insert_invite(&invite)?;
    http::json_response(201, &invite)
}

async fn set_member_role(
    hub: &Hub,
    req: &mut Request,
    caller: &Caller,
    space_id: &str,
    target_user_id: &str,
) -> Result<Response, AppError> {
    let db = hub.db();
    require_space_permission(
        &db,
        space_id,
        &caller.user_id,
        Permissions::ADMINISTRATOR,
        "administrator",
    )?;
    let target = db
        .member(space_id, target_user_id)?
        .ok_or_else(|| AppError::not_found("member not found"))?;
    let body: SetMemberRoleRequest = http::read_json(req).await?;
    let role = db
        .role_by_id(body.role_id.as_str())?
        .ok_or_else(|| AppError::validation("role does not exist"))?;
    if role.space_id.as_str() != space_id {
        return Err(AppError::validation("role does not belong to this space"));
    }
    db.update_member_role(space_id, target_user_id, role.id.as_str())?;
    let mut updated = target;
    updated.role_id = role.id;
    http::json_response(200, &updated)
}

async fn kick_member(
    hub: &Hub,
    caller: &Caller,
    space_id: &str,
    target_user_id: &str,
) -> Result<Response, AppError> {
    let db = hub.db();
    let (space, _actor, _perms) = require_space_permission(
        &db,
        space_id,
        &caller.user_id,
        Permissions::KICK,
        "kick members",
    )?;
    if db.member(space_id, target_user_id)?.is_none() {
        return Err(AppError::not_found("member not found"));
    }
    if space.owner_id.as_str() == target_user_id {
        return Err(AppError::forbidden("the space owner cannot be kicked"));
    }
    db.delete_member(space_id, target_user_id)?;
    let target_id = target_user_id.to_owned();
    let _ = hub.send_ephemeral(
        ServerEvent::ResyncRequired {
            reason: "member_kicked".to_owned(),
        },
        |att| att.user_id == target_id,
    );
    http::empty_response(204)
}

fn normalize_reason(raw: Option<&str>) -> Result<Option<String>, AppError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        return Ok(None);
    }
    if cleaned.chars().count() > 500 {
        return Err(AppError::validation(
            "reason must be at most 500 characters",
        ));
    }
    Ok(Some(cleaned.to_owned()))
}

async fn ban_user(
    hub: &Hub,
    req: &mut Request,
    caller: &Caller,
    space_id: &str,
) -> Result<Response, AppError> {
    let db = hub.db();
    let (space, _actor, _perms) = require_space_permission(
        &db,
        space_id,
        &caller.user_id,
        Permissions::BAN,
        "ban members",
    )?;
    let body: BanUserRequest = http::read_json(req).await?;
    if body.user_id.as_str() == space.owner_id.as_str() {
        return Err(AppError::forbidden("the space owner cannot be banned"));
    }
    if db.user_by_id(body.user_id.as_str())?.is_none() {
        return Err(AppError::not_found("user not found"));
    }
    let reason = normalize_reason(body.reason.as_deref())?;
    // `delete_recent_secs` is reserved for optional message cleanup in a future revision;
    // v1 keeps the user's existing messages so bans never silently destroy history.
    let _reserved_cleanup = body.delete_recent_secs;

    let now = util::now_ms();
    let ban = BanEntry {
        space_id: space_id.into(),
        user_id: body.user_id.clone(),
        created_by: caller.user_id.as_str().into(),
        created_at: now,
        reason,
    };
    db.upsert_ban(&ban)?;
    if db.member(space_id, body.user_id.as_str())?.is_some() {
        db.delete_member(space_id, body.user_id.as_str())?;
    }
    http::empty_response(204)
}

async fn unban_user(
    hub: &Hub,
    caller: &Caller,
    space_id: &str,
    target_user_id: &str,
) -> Result<Response, AppError> {
    let db = hub.db();
    require_space_permission(
        &db,
        space_id,
        &caller.user_id,
        Permissions::BAN,
        "ban members",
    )?;
    if db.ban_entry(space_id, target_user_id)?.is_none() {
        return Err(AppError::not_found("ban not found"));
    }
    db.delete_ban(space_id, target_user_id)?;
    http::empty_response(204)
}

async fn create_role(
    hub: &Hub,
    req: &mut Request,
    caller: &Caller,
    space_id: &str,
) -> Result<Response, AppError> {
    let db = hub.db();
    require_space_permission(
        &db,
        space_id,
        &caller.user_id,
        Permissions::ADMINISTRATOR,
        "administrator",
    )?;
    let body: CreateRoleRequest = http::read_json(req).await?;
    let name = normalize_role_name(&body.name).map_err(validation_error)?;
    let position = match body.position {
        Some(p) => p,
        None => db.max_role_position(space_id)?,
    };
    let role = Role {
        id: util::new_ulid()?.into(),
        space_id: space_id.into(),
        name,
        permissions: Permissions::from_bits(body.permissions.bits()),
        position,
        is_default: false,
    };
    db.insert_role(&role)?;
    http::json_response(201, &role)
}

async fn update_role(
    hub: &Hub,
    req: &mut Request,
    caller: &Caller,
    role_id: &str,
) -> Result<Response, AppError> {
    let db = hub.db();
    let role = db
        .role_by_id(role_id)?
        .ok_or_else(|| AppError::not_found("role not found"))?;
    require_space_permission(
        &db,
        role.space_id.as_str(),
        &caller.user_id,
        Permissions::ADMINISTRATOR,
        "administrator",
    )?;
    if role.is_default {
        return Err(AppError::conflict(
            ErrorCode::Conflict,
            "the default @everyone role cannot be modified",
        ));
    }
    let body: UpdateRoleRequest = http::read_json(req).await?;
    let mut updated = role.clone();
    if let Some(name) = body.name {
        updated.name = normalize_role_name(&name).map_err(validation_error)?;
    }
    if let Some(permissions) = body.permissions {
        updated.permissions = Permissions::from_bits(permissions.bits());
    }
    if let Some(position) = body.position {
        updated.position = position;
    }
    if updated != role {
        db.update_role(&updated)?;
    }
    http::json_response(200, &updated)
}

async fn delete_role(hub: &Hub, caller: &Caller, role_id: &str) -> Result<Response, AppError> {
    let db = hub.db();
    let role = db
        .role_by_id(role_id)?
        .ok_or_else(|| AppError::not_found("role not found"))?;
    require_space_permission(
        &db,
        role.space_id.as_str(),
        &caller.user_id,
        Permissions::ADMINISTRATOR,
        "administrator",
    )?;
    if role.is_default {
        return Err(AppError::conflict(
            ErrorCode::Conflict,
            "the default @everyone role cannot be deleted",
        ));
    }
    if !db.members_for_role(role.id.as_str())?.is_empty() {
        return Err(AppError::conflict(
            ErrorCode::Conflict,
            "role is still assigned to members; reassign them before deleting it",
        ));
    }
    db.delete_overwrites_for_role(role.id.as_str())?;
    db.delete_role(role.id.as_str())?;
    http::empty_response(204)
}

fn require_overwrite_manager(
    db: &Db,
    caller: &Caller,
    channel_id: &str,
) -> Result<(Channel, Space), AppError> {
    let channel = load_channel(db, channel_id)?;
    if channel.kind == ChannelKind::Dm {
        return Err(AppError::validation(
            "permission overwrites are not supported on DM channels",
        ));
    }
    let Some(perms) = db.channel_permissions(&channel, &caller.user_id)? else {
        return Err(AppError::not_found("channel not found"));
    };
    if !perms.contains(Permissions::MANAGE_CHANNELS) {
        return Err(AppError::forbidden(
            "missing required channel permission: manage channels",
        ));
    }
    let space_id = channel
        .space_id
        .as_ref()
        .ok_or_else(|| AppError::validation("channel has no parent space"))?;
    let space = db
        .space_by_id(space_id.as_str())?
        .ok_or_else(|| AppError::not_found("space not found"))?;
    Ok((channel, space))
}

async fn put_overwrite(
    hub: &Hub,
    req: &mut Request,
    caller: &Caller,
    channel_id: &str,
) -> Result<Response, AppError> {
    let db = hub.db();
    let (channel, space) = require_overwrite_manager(&db, caller, channel_id)?;
    let body: SetOverwriteRequest = http::read_json(req).await?;
    match &body.target {
        blakevoicex_protocol::OverwriteTarget::Role(role_id) => {
            let role = db
                .role_by_id(role_id.as_str())?
                .ok_or_else(|| AppError::validation("role does not exist"))?;
            if role.space_id.as_str() != space.id.as_str() {
                return Err(AppError::validation("role does not belong to this space"));
            }
        }
        blakevoicex_protocol::OverwriteTarget::User(user_id) => {
            if db.member(space.id.as_str(), user_id.as_str())?.is_none() {
                return Err(AppError::validation("user is not a member of this space"));
            }
        }
    }
    db.upsert_overwrite(
        channel.id.as_str(),
        &body.target,
        Permissions::from_bits(body.allow.bits()),
        Permissions::from_bits(body.deny.bits()),
    )?;
    http::empty_response(204)
}

async fn delete_overwrite(
    hub: &Hub,
    caller: &Caller,
    channel_id: &str,
    kind: &str,
    target_id: &str,
) -> Result<Response, AppError> {
    if !matches!(kind, "role" | "user") {
        return Err(AppError::validation(
            "overwrite target kind must be `role` or `user`",
        ));
    }
    let db = hub.db();
    let (channel, _space) = require_overwrite_manager(&db, caller, channel_id)?;
    db.delete_overwrite(channel.id.as_str(), kind, target_id)?;
    http::empty_response(204)
}

async fn create_dm(hub: &Hub, req: &mut Request, caller: &Caller) -> Result<Response, AppError> {
    let body: CreateDmRequest = http::read_json(req).await?;
    let db = hub.db();
    if body.user_id.as_str() == caller.user_id {
        return Err(AppError::validation("cannot create a DM with yourself"));
    }
    require_profile(&db, &caller.user_id)?;
    if db.user_by_id(body.user_id.as_str())?.is_none() {
        return Err(AppError::not_found("user not found"));
    }
    if db.is_blocked_either_way(&caller.user_id, body.user_id.as_str())? {
        return Err(AppError::forbidden("cannot message a blocked user"));
    }
    if let Some(existing) = db.find_dm_channel(&caller.user_id, body.user_id.as_str())? {
        return http::json_response(200, &existing);
    }
    let channel = Channel {
        id: util::new_ulid()?.into(),
        space_id: None,
        kind: ChannelKind::Dm,
        name: "dm".to_owned(),
        topic: None,
        position: 0,
        created_at: util::now_ms(),
    };
    db.insert_channel(&channel)?;
    db.insert_dm_member(channel.id.as_str(), &caller.user_id)?;
    db.insert_dm_member(channel.id.as_str(), body.user_id.as_str())?;
    let partner_id = body.user_id.as_str().to_owned();
    let _ = hub.send_ephemeral(
        ServerEvent::ResyncRequired {
            reason: "dm_created".to_owned(),
        },
        |att| att.user_id == partner_id,
    );
    http::json_response(200, &channel)
}

// ---- friends & blocks -----------------------------------------------------

fn build_friends_response(hub: &Hub, db: &Db, user_id: &str) -> Result<FriendsResponse, AppError> {
    let friends = db.friends_for_user(user_id)?;
    let blocks = db.blocks_for_user(user_id)?;
    let mut online: HashSet<String> = HashSet::new();
    for ws in hub.state.get_websockets() {
        if let Ok(Some(att)) = ws.deserialize_attachment::<WsAttachment>() {
            online.insert(att.user_id);
        }
    }
    online.insert(user_id.to_owned());
    let mut seen: HashSet<String> = HashSet::new();
    let mut presence = Vec::new();
    for entry in &friends {
        if seen.insert(entry.user.id.as_str().to_owned()) {
            presence.push(Presence {
                user_id: entry.user.id.clone(),
                status: if online.contains(entry.user.id.as_str()) {
                    PresenceStatus::Online
                } else {
                    PresenceStatus::Offline
                },
                last_seen_at: None,
            });
        }
    }
    Ok(FriendsResponse {
        friends,
        blocks,
        presence,
    })
}

fn notify_friends_updated(hub: &Hub, user_a: &str, user_b: &str) {
    let a = user_a.to_owned();
    let b = user_b.to_owned();
    let _ = hub.send_ephemeral(
        ServerEvent::ResyncRequired {
            reason: "friends_updated".to_owned(),
        },
        |att| att.user_id == a || att.user_id == b,
    );
}

async fn list_friends(hub: &Hub, caller: &Caller) -> Result<Response, AppError> {
    let db = hub.db();
    require_profile(&db, &caller.user_id)?;
    let payload = build_friends_response(hub, &db, &caller.user_id)?;
    http::json_response(200, &payload)
}

async fn add_friend(hub: &Hub, req: &mut Request, caller: &Caller) -> Result<Response, AppError> {
    let body: AddFriendRequest = http::read_json(req).await?;
    let raw = body.username.trim().trim_start_matches('@');
    let username = normalize_username(raw).map_err(username_error)?;
    let db = hub.db();
    require_profile(&db, &caller.user_id)?;
    let target = db
        .user_by_username(&username)?
        .ok_or_else(|| AppError::not_found(format!("no user found with username @{username}")))?;
    if target.id == caller.user_id {
        return Err(AppError::validation("you cannot add yourself as a friend"));
    }
    if db.is_blocked_either_way(&caller.user_id, &target.id)? {
        return Err(AppError::forbidden(
            "cannot add a friend while one of you has blocked the other",
        ));
    }
    db.add_friendship(&caller.user_id, &target.id, util::now_ms())?;
    notify_friends_updated(hub, &caller.user_id, &target.id);
    let payload = build_friends_response(hub, &db, &caller.user_id)?;
    http::json_response(201, &payload)
}

async fn remove_friend(
    hub: &Hub,
    caller: &Caller,
    target_user_id: &str,
) -> Result<Response, AppError> {
    let db = hub.db();
    require_profile(&db, &caller.user_id)?;
    db.remove_friendship(&caller.user_id, target_user_id)?;
    notify_friends_updated(hub, &caller.user_id, target_user_id);
    http::empty_response(204)
}

async fn block_user(hub: &Hub, req: &mut Request, caller: &Caller) -> Result<Response, AppError> {
    let body: BlockUserRequest = http::read_json(req).await?;
    let target_id = body.user_id.as_str();
    if target_id == caller.user_id {
        return Err(AppError::validation("you cannot block yourself"));
    }
    let db = hub.db();
    require_profile(&db, &caller.user_id)?;
    if db.user_by_id(target_id)?.is_none() {
        return Err(AppError::not_found("user not found"));
    }
    db.add_block(&caller.user_id, target_id, util::now_ms())?;
    db.remove_friendship(&caller.user_id, target_id)?;
    notify_friends_updated(hub, &caller.user_id, target_id);
    http::empty_response(204)
}

async fn unblock_user(
    hub: &Hub,
    caller: &Caller,
    target_user_id: &str,
) -> Result<Response, AppError> {
    let db = hub.db();
    require_profile(&db, &caller.user_id)?;
    db.remove_block(&caller.user_id, target_user_id)?;
    notify_friends_updated(hub, &caller.user_id, target_user_id);
    http::empty_response(204)
}

// ---- messages, reactions, read state, typing ------------------------------

async fn list_messages(
    hub: &Hub,
    req: &Request,
    caller: &Caller,
    channel_id: &str,
) -> Result<Response, AppError> {
    let db = hub.db();
    let channel = load_channel(&db, channel_id)?;
    require_channel_permission(
        &db,
        &channel,
        &caller.user_id,
        Permissions::VIEW,
        "view channel history",
    )?;
    ensure_text_channel(&channel)?;

    let limit = match http::query_param(req, "limit") {
        None => DEFAULT_MESSAGE_PAGE,
        Some(raw) => {
            let parsed = raw.trim().parse::<usize>().map_err(|_| {
                AppError::bad_request("query parameter `limit` must be a positive integer")
            })?;
            if parsed == 0 {
                return Err(AppError::validation("limit must be at least 1"));
            }
            parsed.min(MAX_MESSAGES_PER_PAGE)
        }
    };
    let before = match http::query_param(req, "before") {
        None => None,
        Some(raw) => {
            let raw = raw.trim().to_owned();
            if !is_ulid(&raw) {
                return Err(AppError::validation(
                    "query parameter `before` must be a valid ULID message id",
                ));
            }
            Some(raw)
        }
    };
    let (messages, has_more) = db.messages_page(channel.id.as_str(), before.as_deref(), limit)?;
    let next_before = if has_more {
        messages.first().map(|m| m.id.clone())
    } else {
        None
    };
    http::json_response(
        200,
        &MessagePage {
            messages,
            has_more,
            next_before,
        },
    )
}

async fn post_message(
    hub: &Hub,
    req: &mut Request,
    caller: &Caller,
    channel_id: &str,
) -> Result<Response, AppError> {
    let db = hub.db();
    let channel = load_channel(&db, channel_id)?;
    ensure_text_channel(&channel)?;
    require_channel_permission(
        &db,
        &channel,
        &caller.user_id,
        Permissions::VIEW.with(Permissions::SEND),
        "view and send messages",
    )?;
    hub.check_rate(&format!("message:{}", caller.user_id), 30, 60_000)?;

    let body: CreateMessageRequest = http::read_json(req).await?;
    if !body.id.is_valid_ulid() {
        return Err(AppError::validation(
            "message id must be a 26-character ULID",
        ));
    }
    let text = normalize_message_text(&body.text).map_err(validation_error)?;

    // Idempotent retry check runs before attachment/reply validation because attachments are
    // already bound to the stored message on retry.
    if let Some(existing_row) = db.message_row_by_id(body.id.as_str())? {
        if existing_row.author_id == caller.user_id
            && existing_row.channel_id == channel.id.as_str()
            && existing_row.text == text
        {
            let existing = db.hydrate_message(&existing_row)?;
            return http::json_response(200, &existing);
        }
        return Err(AppError::conflict(
            ErrorCode::Conflict,
            "message id already exists with different content",
        ));
    }

    let reply_to = match &body.reply_to {
        None => None,
        Some(reply) => {
            if !reply.is_valid_ulid() {
                return Err(AppError::validation("reply_to must be a valid ULID"));
            }
            let Some(target) = db.message_row_by_id(reply.as_str())? else {
                return Err(AppError::validation(
                    "reply_to message does not exist in this channel",
                ));
            };
            if target.channel_id != channel.id.as_str() {
                return Err(AppError::validation(
                    "reply_to message does not exist in this channel",
                ));
            }
            Some(reply.as_str().to_owned())
        }
    };

    if let Some(signature) = &body.signature {
        validate_signature(signature).map_err(validation_error)?;
    }
    if body.attachment_ids.len() > MAX_ATTACHMENTS_PER_MESSAGE {
        return Err(AppError::validation(format!(
            "a message may reference at most {MAX_ATTACHMENTS_PER_MESSAGE} attachments"
        )));
    }
    let mut seen_attachments: HashSet<&str> = HashSet::new();
    for attachment_id in &body.attachment_ids {
        if !seen_attachments.insert(attachment_id.as_str()) {
            return Err(AppError::validation("duplicate attachment id in message"));
        }
        let Some(attachment) = db.attachment_by_id(attachment_id.as_str())? else {
            return Err(AppError::validation("attachment does not exist"));
        };
        if attachment.channel_id != channel.id.as_str() || attachment.message_id.is_some() {
            return Err(AppError::validation(
                "attachment is unavailable for this channel or already attached",
            ));
        }
    }

    let now = util::now_ms();
    db.insert_message(
        body.id.as_str(),
        channel.id.as_str(),
        &caller.user_id,
        &text,
        reply_to.as_deref(),
        now,
        body.signature.as_deref().map(str::trim),
    )?;
    for attachment_id in &body.attachment_ids {
        let bound = db.bind_attachment(
            attachment_id.as_str(),
            channel.id.as_str(),
            body.id.as_str(),
        )?;
        if bound != 1 {
            return Err(AppError::conflict(
                ErrorCode::Conflict,
                "attachment was claimed concurrently; retry the request",
            ));
        }
    }
    let message = db
        .message_by_id(body.id.as_str())?
        .ok_or_else(|| AppError::internal("failed to reload stored message"))?;
    hub.broadcast_channel_event(
        &db,
        channel.id.as_str(),
        ServerEvent::MessageCreatedOrUpdated {
            message: Box::new(message.clone()),
        },
        None,
        true,
    )?;
    http::json_response(201, &message)
}

async fn edit_message(
    hub: &Hub,
    req: &mut Request,
    caller: &Caller,
    message_id: &str,
) -> Result<Response, AppError> {
    let db = hub.db();
    let row = db
        .message_row_by_id(message_id)?
        .ok_or_else(|| AppError::not_found("message not found"))?;
    let channel = load_channel(&db, &row.channel_id)?;
    ensure_text_channel(&channel)?;
    require_channel_permission(
        &db,
        &channel,
        &caller.user_id,
        Permissions::VIEW.with(Permissions::SEND),
        "view and send messages",
    )?;
    if row.author_id != caller.user_id {
        return Err(AppError::forbidden("only the message author can edit it"));
    }
    let body: EditMessageRequest = http::read_json(req).await?;
    let text = normalize_message_text(&body.text).map_err(validation_error)?;
    if text == row.text {
        let current = db.hydrate_message(&row)?;
        return http::json_response(200, &current);
    }
    db.update_message_text(row.id.as_str(), &text, util::now_ms())?;
    let updated = db
        .message_by_id(row.id.as_str())?
        .ok_or_else(|| AppError::internal("failed to reload edited message"))?;
    hub.broadcast_channel_event(
        &db,
        channel.id.as_str(),
        ServerEvent::MessageCreatedOrUpdated {
            message: Box::new(updated.clone()),
        },
        None,
        true,
    )?;
    http::json_response(200, &updated)
}

async fn delete_message(
    hub: &Hub,
    caller: &Caller,
    message_id: &str,
) -> Result<Response, AppError> {
    let db = hub.db();
    let row = db
        .message_row_by_id(message_id)?
        .ok_or_else(|| AppError::not_found("message not found"))?;
    let channel = load_channel(&db, &row.channel_id)?;
    let Some(perms) = db.channel_permissions(&channel, &caller.user_id)? else {
        return Err(AppError::not_found("message not found"));
    };
    if !perms.contains(Permissions::VIEW) {
        return Err(AppError::forbidden(
            "missing required channel permission: view messages",
        ));
    }
    let is_author = row.author_id == caller.user_id;
    if !is_author && !perms.contains(Permissions::MANAGE_MESSAGES) {
        return Err(AppError::forbidden(
            "only the author or a member with manage-messages permission can delete this message",
        ));
    }

    // Remove reactions and attachment metadata/bytes along with the message.
    db.delete_reactions_for_message(row.id.as_str())?;
    db.delete_attachments_for_message(row.id.as_str())?;
    db.delete_message_row(row.id.as_str())?;

    hub.broadcast_channel_event(
        &db,
        channel.id.as_str(),
        ServerEvent::MessageDeleted {
            channel_id: channel.id.clone(),
            message_id: row.id.clone().into(),
        },
        None,
        true,
    )?;
    http::empty_response(204)
}

async fn add_reaction(
    hub: &Hub,
    req: &mut Request,
    caller: &Caller,
    message_id: &str,
) -> Result<Response, AppError> {
    let db = hub.db();
    let row = db
        .message_row_by_id(message_id)?
        .ok_or_else(|| AppError::not_found("message not found"))?;
    let channel = load_channel(&db, &row.channel_id)?;
    require_channel_permission(
        &db,
        &channel,
        &caller.user_id,
        Permissions::VIEW.with(Permissions::SEND),
        "view and send messages",
    )?;
    let body: ReactionRequest = http::read_json(req).await?;
    let emoji = validate_emoji(&body.emoji).map_err(validation_error)?;
    let changed = db.add_reaction(row.id.as_str(), &caller.user_id, &emoji, util::now_ms())?;
    let message = db
        .message_by_id(row.id.as_str())?
        .ok_or_else(|| AppError::internal("failed to reload reacted message"))?;
    if changed {
        hub.broadcast_channel_event(
            &db,
            channel.id.as_str(),
            ServerEvent::MessageCreatedOrUpdated {
                message: Box::new(message.clone()),
            },
            None,
            true,
        )?;
    }
    http::json_response(200, &message)
}

async fn remove_reaction(
    hub: &Hub,
    caller: &Caller,
    message_id: &str,
    emoji: &str,
) -> Result<Response, AppError> {
    let db = hub.db();
    let row = db
        .message_row_by_id(message_id)?
        .ok_or_else(|| AppError::not_found("message not found"))?;
    let channel = load_channel(&db, &row.channel_id)?;
    require_channel_permission(
        &db,
        &channel,
        &caller.user_id,
        Permissions::VIEW,
        "view messages",
    )?;
    let emoji = validate_emoji(emoji).map_err(validation_error)?;
    let changed = db.remove_reaction(row.id.as_str(), &caller.user_id, &emoji)?;
    let message = db
        .message_by_id(row.id.as_str())?
        .ok_or_else(|| AppError::internal("failed to reload reacted message"))?;
    if changed {
        hub.broadcast_channel_event(
            &db,
            channel.id.as_str(),
            ServerEvent::MessageCreatedOrUpdated {
                message: Box::new(message.clone()),
            },
            None,
            true,
        )?;
    }
    http::json_response(200, &message)
}

async fn mark_read(
    hub: &Hub,
    req: &mut Request,
    caller: &Caller,
    channel_id: &str,
) -> Result<Response, AppError> {
    let db = hub.db();
    let channel = load_channel(&db, channel_id)?;
    ensure_text_channel(&channel)?;
    require_channel_permission(
        &db,
        &channel,
        &caller.user_id,
        Permissions::VIEW,
        "view messages",
    )?;
    let body: MarkReadRequest = http::read_json(req).await?;
    if !body.message_id.is_valid_ulid() {
        return Err(AppError::validation("message_id must be a valid ULID"));
    }
    let Some(target) = db.message_row_by_id(body.message_id.as_str())? else {
        return Err(AppError::validation(
            "message_id does not exist in this channel",
        ));
    };
    if target.channel_id != channel.id.as_str() {
        return Err(AppError::validation(
            "message_id does not exist in this channel",
        ));
    }
    let state = ReadState {
        user_id: caller.user_id.as_str().into(),
        channel_id: channel.id.clone(),
        last_read_message_id: body.message_id,
        updated_at: util::now_ms(),
    };
    db.upsert_read_state(&state)?;
    http::json_response(200, &state)
}

async fn send_typing(hub: &Hub, caller: &Caller, channel_id: &str) -> Result<Response, AppError> {
    const TYPING_TTL_MS: i64 = 8_000;
    let db = hub.db();
    let channel = load_channel(&db, channel_id)?;
    ensure_text_channel(&channel)?;
    require_channel_permission(
        &db,
        &channel,
        &caller.user_id,
        Permissions::VIEW.with(Permissions::SEND),
        "view and send messages",
    )?;
    hub.broadcast_channel_event(
        &db,
        channel.id.as_str(),
        ServerEvent::Typing {
            channel_id: channel.id.clone(),
            user_id: caller.user_id.as_str().into(),
            expires_at: util::now_ms().saturating_add(TYPING_TTL_MS),
        },
        Some(&caller.user_id),
        false,
    )?;
    http::empty_response(204)
}

// ---- files ----------------------------------------------------------------

async fn upload_file(
    hub: &Hub,
    req: &mut Request,
    caller: &Caller,
    channel_id: &str,
) -> Result<Response, AppError> {
    let db = hub.db();
    let channel = load_channel(&db, channel_id)?;
    ensure_text_channel(&channel)?;
    require_channel_permission(
        &db,
        &channel,
        &caller.user_id,
        Permissions::VIEW.with(Permissions::SEND),
        "view and send messages",
    )?;
    hub.check_rate(&format!("upload:{}", caller.user_id), 10, 60_000)?;

    // Reject declared oversized uploads before buffering the body when Content-Length is sent.
    if let Some(raw_len) = http::header(req, "content-length") {
        if let Ok(declared) = raw_len.parse::<u64>() {
            if let Err(err) = files::validate_upload_size(declared) {
                return Err(AppError::payload_too_large(err.message()));
            }
        }
    }
    let filename = files::uploaded_filename(http::header(req, "x-file-name").as_deref());
    let content_type = files::normalize_content_type(http::header(req, "content-type").as_deref());
    let bytes = req
        .bytes()
        .await
        .map_err(|_| AppError::bad_request("could not read upload body"))?;
    let size = bytes.len() as u64;
    if let Err(err) = files::validate_upload_size(size) {
        return Err(AppError::payload_too_large(err.message()));
    }

    let attachment = Attachment {
        id: util::new_ulid()?.into(),
        channel_id: channel.id.clone(),
        message_id: None,
        name: filename,
        size,
        content_type,
        created_at: util::now_ms(),
    };
    db.insert_attachment(&attachment, &bytes)?;
    http::json_response(201, &attachment)
}

async fn download_attachment(
    hub: &Hub,
    caller: &Caller,
    attachment_id: &str,
) -> Result<Response, AppError> {
    let db = hub.db();
    let row = db
        .attachment_by_id(attachment_id)?
        .ok_or_else(|| AppError::not_found("attachment not found"))?;
    let channel = db
        .channel_by_id(&row.channel_id)?
        .ok_or_else(|| AppError::not_found("attachment not found"))?;
    // Permissions are re-checked on every download; lost access revokes old URLs immediately.
    let Some(perms) = db.channel_permissions(&channel, &caller.user_id)? else {
        return Err(AppError::not_found("attachment not found"));
    };
    if !perms.contains(Permissions::VIEW) {
        return Err(AppError::forbidden(
            "missing required channel permission: view messages",
        ));
    }

    let data_len = row.data.len() as u64;
    // Every download is metered; crossing the monthly threshold switches transport modes.
    hub.account_download_bytes(&db, data_len)?;
    if let Err(err) = hub.evaluate_quota(&db) {
        console_error!("quota evaluation after download failed: {err:?}");
    }
    let headers = files::download_headers(&row.name, data_len);
    let mut builder = Response::builder().with_status(200);
    for (name, value) in headers {
        builder = builder.with_header(&name, &value).map_err(AppError::from)?;
    }
    Ok(builder.fixed(row.data))
}

// ---- voice (LiveKit) ------------------------------------------------------

struct LiveKitConfig {
    url: String,
    api_key: String,
    api_secret: String,
}

fn livekit_config(env: &worker::Env) -> Result<LiveKitConfig, AppError> {
    let url = util::env_secret(env, "LIVEKIT_URL");
    let api_key = util::env_secret(env, "LIVEKIT_API_KEY");
    let api_secret = util::env_secret(env, "LIVEKIT_API_SECRET");
    match (url, api_key, api_secret) {
        (Some(url), Some(api_key), Some(api_secret)) => Ok(LiveKitConfig {
            url,
            api_key,
            api_secret,
        }),
        _ => Err(AppError::voice_unavailable(
            "Voice is unavailable: configure LIVEKIT_URL, LIVEKIT_API_KEY and LIVEKIT_API_SECRET as Worker variables/secrets.",
        )),
    }
}

fn voice_seconds_since(row: &VoiceSessionRow, now_ms: i64) -> u64 {
    if row.joined_at <= 0 {
        return 0;
    }
    (now_ms.saturating_sub(row.joined_at).max(0) / 1000) as u64
}

fn broadcast_voice_state(hub: &Hub, db: &Db, channel_id: &str) -> Result<(), AppError> {
    let state = db.voice_state_for_channel(channel_id)?;
    hub.broadcast_channel_event(
        db,
        channel_id,
        ServerEvent::VoiceState { state },
        None,
        false,
    )
}

/// Remove one voice row, account its elapsed participant-seconds, and broadcast the updated
/// channel roster. Returns `true` when a row was removed.
fn leave_voice_row(hub: &Hub, db: &Db, row: &VoiceSessionRow) -> Result<bool, AppError> {
    let now = util::now_ms();
    let seconds = voice_seconds_since(row, now);
    let removed = db.delete_voice_session(row.channel_id.as_str(), row.user_id.as_str())?;
    if removed > 0 {
        hub.account_voice_seconds(db, seconds)?;
        broadcast_voice_state(hub, db, row.channel_id.as_str())?;
        Ok(true)
    } else {
        Ok(false)
    }
}

async fn join_voice(hub: &Hub, caller: &Caller, channel_id: &str) -> Result<Response, AppError> {
    let db = hub.db();
    let channel = load_channel(&db, channel_id)?;
    ensure_voice_channel(&channel)?;
    let perms = require_channel_permission(
        &db,
        &channel,
        &caller.user_id,
        Permissions::CONNECT,
        "connect to voice",
    )?;
    let user = require_profile(&db, &caller.user_id)?;
    // Missing LiveKit configuration is reported only after authorization checks pass.
    let config = livekit_config(&hub.env)?;

    let now_ms = util::now_ms();
    let now_secs = now_ms.div_euclid(1000);
    let room = format!("{LIVEKIT_ROOM_PREFIX}{}", channel.id.as_str());
    let can_speak = perms.contains(Permissions::SPEAK);
    let can_share_screen = perms.contains(Permissions::SHARE_SCREEN);
    let minted = voice::mint_livekit_token(
        &config.api_key,
        &config.api_secret,
        &caller.user_id,
        &user.username,
        &room,
        can_speak,
        can_share_screen,
        now_secs,
        voice::LIVEKIT_TOKEN_TTL_SECS,
    )
    .map_err(|err| {
        AppError::voice_unavailable(format!("LiveKit is not configured correctly: {err}"))
    })?;

    // A user participates in at most one voice channel at a time.
    let other_sessions: Vec<VoiceSessionRow> = db
        .voice_sessions_for_user(&caller.user_id)?
        .into_iter()
        .filter(|row| row.channel_id != channel.id.as_str())
        .collect();
    for row in other_sessions {
        leave_voice_row(hub, &db, &row)?;
    }

    let session = match db.voice_session(channel.id.as_str(), &caller.user_id)? {
        Some(existing) => VoiceSessionRow {
            last_seen_at: now_ms,
            ..existing
        },
        None => VoiceSessionRow {
            id: util::new_ulid()?,
            channel_id: channel.id.as_str().to_owned(),
            user_id: caller.user_id.clone(),
            muted: false,
            deafened: false,
            speaking: false,
            screen_sharing: false,
            joined_at: now_ms,
            last_seen_at: now_ms,
        },
    };
    db.upsert_voice_session(&session)?;
    broadcast_voice_state(hub, &db, channel.id.as_str())?;

    http::json_response(
        200,
        &VoiceTokenResponse {
            url: config.url,
            room,
            token: minted.token,
            identity: caller.user_id.clone(),
            expires_at: minted.expires_at,
            can_publish: minted.can_publish,
            can_share_screen: minted.can_share_screen,
        },
    )
}

async fn update_voice(
    hub: &Hub,
    req: &mut Request,
    caller: &Caller,
    channel_id: &str,
) -> Result<Response, AppError> {
    let db = hub.db();
    let channel = load_channel(&db, channel_id)?;
    ensure_voice_channel(&channel)?;
    require_channel_permission(
        &db,
        &channel,
        &caller.user_id,
        Permissions::CONNECT,
        "connect to voice",
    )?;
    if db
        .voice_session(channel.id.as_str(), &caller.user_id)?
        .is_none()
    {
        return Err(AppError::not_found(
            "you are not connected to this voice channel",
        ));
    }
    let body: VoiceSelfState = http::read_json(req).await?;
    let changed = db.update_voice_state(
        channel.id.as_str(),
        &caller.user_id,
        body.muted,
        body.deafened,
        body.speaking,
        body.screen_sharing,
        util::now_ms(),
    )?;
    if changed == 0 {
        return Err(AppError::not_found(
            "you are not connected to this voice channel",
        ));
    }
    broadcast_voice_state(hub, &db, channel.id.as_str())?;
    http::empty_response(204)
}

async fn leave_voice(hub: &Hub, caller: &Caller, channel_id: &str) -> Result<Response, AppError> {
    let db = hub.db();
    let channel = load_channel(&db, channel_id)?;
    ensure_voice_channel(&channel)?;
    if let Some(row) = db.voice_session(channel.id.as_str(), &caller.user_id)? {
        leave_voice_row(hub, &db, &row)?;
    }
    http::empty_response(204)
}

fn webhook_event_name(event: &serde_json::Value) -> &str {
    event.get("event").and_then(|v| v.as_str()).unwrap_or("")
}

/// LiveKit webhook receiver. This route does not use Firebase auth: it is authenticated by
/// LiveKit's own HS256 JWT (`Authorization: Bearer ...`) whose `sha256` claim covers the raw
/// body. Handler logic is deliberately minimal and never panics on malformed payloads.
async fn handle_voice_webhook(hub: &Hub, req: &mut Request) -> Result<Response, AppError> {
    let Some(api_secret) = util::env_secret(&hub.env, "LIVEKIT_API_SECRET") else {
        return Err(AppError::voice_unavailable(
            "Voice webhook is unavailable: LIVEKIT_API_SECRET is not configured on the Worker.",
        ));
    };
    let auth_header = http::header(req, "authorization");
    let raw_body = req
        .bytes()
        .await
        .map_err(|_| AppError::bad_request("could not read webhook body"))?;
    let Some(auth_header) = auth_header else {
        return Err(AppError::unauthorized(
            "missing LiveKit webhook Authorization header",
        ));
    };
    let now_secs = util::now_secs();
    let claims =
        voice::verify_livekit_webhook(&api_secret, Some(&auth_header), &raw_body, now_secs)
            .map_err(|err| AppError::invalid_token(format!("invalid LiveKit webhook: {err}")))?;

    if let Some(api_key) = util::env_secret(&hub.env, "LIVEKIT_API_KEY") {
        if claims.get("iss").and_then(|v| v.as_str()) != Some(api_key.as_str()) {
            return Err(AppError::invalid_token(
                "webhook issuer does not match LIVEKIT_API_KEY",
            ));
        }
    }

    let event: serde_json::Value = serde_json::from_slice(&raw_body)
        .map_err(|_| AppError::bad_request("webhook body is not valid JSON"))?;
    let name = webhook_event_name(&event);
    let room_name = event
        .pointer("/room/name")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let identity = event
        .pointer("/participant/identity")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let db = hub.db();
    let now_ms = util::now_ms();

    match name {
        "participant_left" | "participantLeft" => {
            if !identity.is_empty() {
                if let Some(channel_id) = room_name.strip_prefix(LIVEKIT_ROOM_PREFIX) {
                    if let Some(row) = db.voice_session(channel_id, identity)? {
                        leave_voice_row(hub, &db, &row)?;
                    }
                }
            }
        }
        "room_finished" | "roomFinished" => {
            if let Some(channel_id) = room_name.strip_prefix(LIVEKIT_ROOM_PREFIX) {
                let rows = db.voice_sessions_for_channel(channel_id)?;
                if !rows.is_empty() {
                    for row in &rows {
                        let seconds = voice_seconds_since(row, now_ms);
                        db.delete_voice_session(row.channel_id.as_str(), row.user_id.as_str())?;
                        hub.account_voice_seconds(&db, seconds)?;
                    }
                    broadcast_voice_state(hub, &db, channel_id)?;
                }
            }
        }
        "participant_joined" | "participantJoined" => {
            if !identity.is_empty() {
                if let Some(channel_id) = room_name.strip_prefix(LIVEKIT_ROOM_PREFIX) {
                    if let Some(channel) = db.channel_by_id(channel_id)? {
                        if channel.kind == ChannelKind::Voice
                            && db.voice_session(channel_id, identity)?.is_none()
                        {
                            let row = VoiceSessionRow {
                                id: util::new_ulid()?,
                                channel_id: channel_id.to_owned(),
                                user_id: identity.to_owned(),
                                muted: false,
                                deafened: false,
                                speaking: false,
                                screen_sharing: false,
                                joined_at: now_ms,
                                last_seen_at: now_ms,
                            };
                            db.upsert_voice_session(&row)?;
                            broadcast_voice_state(hub, &db, channel_id)?;
                        }
                    }
                }
            }
        }
        _ => {
            // Other LiveKit events (track published, room started, etc.) are acknowledged
            // without changing hub state.
        }
    }

    // Voice seconds accrued by a leave event may cross the monthly threshold.
    hub.evaluate_quota(&db)?;
    http::json_response(200, &json!({ "ok": true }))
}
