//! Typed REST client for the BlakeVoiceX Worker API.
//!
//! Every call attaches `Authorization: Bearer <Firebase ID token>` and
//! `X-Protocol-Version`, retries once after refreshing the token on HTTP 401, and parses
//! non-2xx bodies into [`CoreError::Api`] using the shared [`ApiErrorBody`] shape.

use crate::auth::FirebaseAuth;
use crate::error::CoreError;
use crate::util::percent_encode_segment;
use blakevoicex_protocol::{
    AddFriendRequest, Attachment, AttachmentId, BanUserRequest, BlockUserRequest, Channel,
    ChannelId, CreateChannelRequest, CreateDmRequest, CreateInviteRequest, CreateMessageRequest,
    CreateRoleRequest, CreateSpaceRequest, CreateSpaceResponse, EditMessageRequest, ErrorCode,
    ExportBundle, FriendsResponse, HealthResponse, Invite, JoinSpaceRequest, JoinSpaceResponse,
    MarkReadRequest, Member, Message, MessageId, MessagePage, ReactionRequest, ReadState, Role,
    RoleId, SessionRequest, SessionResponse, SetMemberRoleRequest, SetOverwriteRequest, SpaceId,
    SyncRequest, SyncResponse, UpdateRoleRequest, UsageReport, UsageSummary, UserId,
    VoiceSelfState, VoiceTokenResponse, FILE_NAME_HEADER, PROTOCOL_VERSION,
    PROTOCOL_VERSION_HEADER,
};
use reqwest::Method;
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::sync::Arc;

/// Join a base URL and an absolute API path.
pub fn api_url(base: &str, path: &str) -> String {
    let base = base.trim_end_matches('/');
    if path.starts_with('/') {
        format!("{base}{path}")
    } else {
        format!("{base}/{path}")
    }
}

/// Build the messages path with optional pagination query.
pub fn messages_path(channel_id: &ChannelId, before: Option<&MessageId>, limit: usize) -> String {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    if let Some(before) = before {
        query.append_pair("before", before.as_str());
    }
    query.append_pair("limit", &limit.to_string());
    format!(
        "/v1/channels/{}/messages?{}",
        percent_encode_segment(channel_id.as_str()),
        query.finish()
    )
}

/// Build the reaction path (emoji percent-encoded as a path segment).
pub fn reaction_path(message_id: &MessageId, emoji: &str) -> String {
    format!(
        "/v1/messages/{}/reactions/{}",
        percent_encode_segment(message_id.as_str()),
        percent_encode_segment(emoji)
    )
}

/// Parse a non-2xx response body into a [`CoreError`].
pub fn parse_api_error(status: u16, body: &str) -> CoreError {
    match serde_json::from_str::<blakevoicex_protocol::ApiErrorBody>(body) {
        Ok(parsed) => CoreError::Api(parsed.error),
        Err(_) => CoreError::Http {
            status,
            body: body.chars().take(512).collect(),
        },
    }
}

enum RequestBody {
    Empty,
    Json(serde_json::Value),
    Bytes {
        file_name: String,
        content_type: String,
        data: Vec<u8>,
    },
}

/// REST client for the Worker API.
#[derive(Clone)]
pub struct RestClient {
    http: reqwest::Client,
    base_url: String,
    auth: Option<Arc<FirebaseAuth>>,
}

impl std::fmt::Debug for RestClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RestClient")
            .field("base_url", &self.base_url)
            .finish_non_exhaustive()
    }
}

impl RestClient {
    /// Create a client. When `auth` is `Some`, requests are authenticated and 401 triggers a
    /// single token refresh + retry.
    pub fn new(
        base_url: impl Into<String>,
        http: reqwest::Client,
        auth: Option<Arc<FirebaseAuth>>,
    ) -> Self {
        Self {
            http,
            base_url: base_url.into().trim_end_matches('/').to_owned(),
            auth,
        }
    }

    /// Base URL of the Worker.
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Return a valid ID token from the attached auth client.
    pub async fn id_token(&self) -> Result<String, CoreError> {
        match &self.auth {
            Some(auth) => auth.ensure_id_token().await,
            None => Err(CoreError::Auth(
                "No authentication client configured.".to_owned(),
            )),
        }
    }

    async fn execute(
        &self,
        method: Method,
        path_and_query: &str,
        body: &RequestBody,
        authenticated: bool,
    ) -> Result<(u16, Vec<u8>), CoreError> {
        let url = api_url(&self.base_url, path_and_query);
        let use_auth = authenticated && self.auth.is_some();
        for attempt in 0..2 {
            let token = if use_auth {
                let auth = match &self.auth {
                    Some(auth) => auth,
                    None => {
                        return Err(CoreError::Auth(
                            "No authentication client configured.".to_owned(),
                        ))
                    }
                };
                Some(if attempt == 0 {
                    auth.ensure_id_token().await?
                } else {
                    auth.force_refresh().await?
                })
            } else {
                None
            };

            let mut request = self
                .http
                .request(method.clone(), &url)
                .header(PROTOCOL_VERSION_HEADER, PROTOCOL_VERSION.to_string());
            if let Some(token) = token {
                request = request.bearer_auth(token);
            }
            request = match body {
                RequestBody::Empty => request,
                RequestBody::Json(value) => request.json(value),
                RequestBody::Bytes {
                    file_name,
                    content_type,
                    data,
                } => request
                    .header(FILE_NAME_HEADER, file_name.as_str())
                    .header(reqwest::header::CONTENT_TYPE, content_type.as_str())
                    .body(data.clone()),
            };

            let response = request.send().await.map_err(|e| {
                CoreError::Network(format!("{method} {path_and_query} failed: {e}"))
            })?;
            let status = response.status().as_u16();
            let bytes = response
                .bytes()
                .await
                .map_err(|e| {
                    CoreError::Network(format!("reading response for {path_and_query}: {e}"))
                })?
                .to_vec();

            if status == 401 && use_auth && attempt == 0 {
                continue;
            }
            if (200..300).contains(&status) {
                return Ok((status, bytes));
            }
            let text = String::from_utf8_lossy(&bytes);
            return Err(parse_api_error(status, &text));
        }
        Err(CoreError::Auth(
            "Request failed after token refresh.".to_owned(),
        ))
    }

    async fn json_request<B: Serialize>(
        &self,
        method: Method,
        path_and_query: &str,
        body: Option<&B>,
        authenticated: bool,
    ) -> Result<Vec<u8>, CoreError> {
        let body =
            match body {
                Some(value) => RequestBody::Json(serde_json::to_value(value).map_err(|e| {
                    CoreError::Protocol(format!("could not encode request body: {e}"))
                })?),
                None => RequestBody::Empty,
            };
        let (_, bytes) = self
            .execute(method, path_and_query, &body, authenticated)
            .await?;
        Ok(bytes)
    }

    async fn json<T: DeserializeOwned, B: Serialize>(
        &self,
        method: Method,
        path_and_query: &str,
        body: Option<&B>,
    ) -> Result<T, CoreError> {
        let bytes = self
            .json_request(method, path_and_query, body, true)
            .await?;
        serde_json::from_slice(&bytes).map_err(|e| {
            CoreError::Protocol(format!("unexpected response for {path_and_query}: {e}"))
        })
    }

    async fn json_ok<B: Serialize>(
        &self,
        method: Method,
        path_and_query: &str,
        body: Option<&B>,
    ) -> Result<(), CoreError> {
        let _ = self
            .json_request(method, path_and_query, body, true)
            .await?;
        Ok(())
    }

    // ---- health -----------------------------------------------------------

    /// `GET /v1/health` (unauthenticated).
    pub async fn health(&self) -> Result<HealthResponse, CoreError> {
        let bytes = self
            .json_request::<()>(Method::GET, "/v1/health", None, false)
            .await?;
        serde_json::from_slice(&bytes)
            .map_err(|e| CoreError::Protocol(format!("unexpected health response: {e}")))
    }

    // ---- session ----------------------------------------------------------

    /// `POST /v1/session`.
    pub async fn session(&self, request: &SessionRequest) -> Result<SessionResponse, CoreError> {
        self.json(Method::POST, "/v1/session", Some(request)).await
    }

    // ---- spaces / channels / roles -----------------------------------------

    /// `POST /v1/spaces`.
    pub async fn create_space(
        &self,
        request: &CreateSpaceRequest,
    ) -> Result<CreateSpaceResponse, CoreError> {
        self.json(Method::POST, "/v1/spaces", Some(request)).await
    }

    /// `POST /v1/spaces/join`.
    pub async fn join_space(
        &self,
        request: &JoinSpaceRequest,
    ) -> Result<JoinSpaceResponse, CoreError> {
        self.json(Method::POST, "/v1/spaces/join", Some(request))
            .await
    }

    /// `POST /v1/spaces/{space_id}/channels`.
    pub async fn create_channel(
        &self,
        space_id: &SpaceId,
        request: &CreateChannelRequest,
    ) -> Result<Channel, CoreError> {
        let path = format!(
            "/v1/spaces/{}/channels",
            percent_encode_segment(space_id.as_str())
        );
        self.json(Method::POST, &path, Some(request)).await
    }

    /// `POST /v1/spaces/{space_id}/invites`.
    pub async fn create_invite(
        &self,
        space_id: &SpaceId,
        request: &CreateInviteRequest,
    ) -> Result<Invite, CoreError> {
        let path = format!(
            "/v1/spaces/{}/invites",
            percent_encode_segment(space_id.as_str())
        );
        self.json(Method::POST, &path, Some(request)).await
    }

    /// `PATCH /v1/spaces/{space_id}/members/{user_id}`.
    pub async fn set_member_role(
        &self,
        space_id: &SpaceId,
        user_id: &UserId,
        request: &SetMemberRoleRequest,
    ) -> Result<Member, CoreError> {
        let path = format!(
            "/v1/spaces/{}/members/{}",
            percent_encode_segment(space_id.as_str()),
            percent_encode_segment(user_id.as_str())
        );
        self.json(Method::PATCH, &path, Some(request)).await
    }

    /// `DELETE /v1/spaces/{space_id}/members/{user_id}` (kick).
    pub async fn kick_member(&self, space_id: &SpaceId, user_id: &UserId) -> Result<(), CoreError> {
        let path = format!(
            "/v1/spaces/{}/members/{}",
            percent_encode_segment(space_id.as_str()),
            percent_encode_segment(user_id.as_str())
        );
        self.json_ok::<()>(Method::DELETE, &path, None).await
    }

    /// `POST /v1/spaces/{space_id}/bans`.
    pub async fn ban_user(
        &self,
        space_id: &SpaceId,
        request: &BanUserRequest,
    ) -> Result<(), CoreError> {
        let path = format!(
            "/v1/spaces/{}/bans",
            percent_encode_segment(space_id.as_str())
        );
        self.json_ok(Method::POST, &path, Some(request)).await
    }

    /// `DELETE /v1/spaces/{space_id}/bans/{user_id}`.
    pub async fn unban_user(&self, space_id: &SpaceId, user_id: &UserId) -> Result<(), CoreError> {
        let path = format!(
            "/v1/spaces/{}/bans/{}",
            percent_encode_segment(space_id.as_str()),
            percent_encode_segment(user_id.as_str())
        );
        self.json_ok::<()>(Method::DELETE, &path, None).await
    }

    /// `POST /v1/spaces/{space_id}/roles`.
    pub async fn create_role(
        &self,
        space_id: &SpaceId,
        request: &CreateRoleRequest,
    ) -> Result<Role, CoreError> {
        let path = format!(
            "/v1/spaces/{}/roles",
            percent_encode_segment(space_id.as_str())
        );
        self.json(Method::POST, &path, Some(request)).await
    }

    /// `PATCH /v1/roles/{role_id}`.
    pub async fn update_role(
        &self,
        role_id: &RoleId,
        request: &UpdateRoleRequest,
    ) -> Result<Role, CoreError> {
        let path = format!("/v1/roles/{}", percent_encode_segment(role_id.as_str()));
        self.json(Method::PATCH, &path, Some(request)).await
    }

    /// `DELETE /v1/roles/{role_id}`.
    pub async fn delete_role(&self, role_id: &RoleId) -> Result<(), CoreError> {
        let path = format!("/v1/roles/{}", percent_encode_segment(role_id.as_str()));
        self.json_ok::<()>(Method::DELETE, &path, None).await
    }

    /// `PUT /v1/channels/{channel_id}/overwrites`.
    pub async fn set_overwrite(
        &self,
        channel_id: &ChannelId,
        request: &SetOverwriteRequest,
    ) -> Result<(), CoreError> {
        let path = format!(
            "/v1/channels/{}/overwrites",
            percent_encode_segment(channel_id.as_str())
        );
        self.json_ok(Method::PUT, &path, Some(request)).await
    }

    /// `DELETE /v1/channels/{channel_id}/overwrites/{kind}/{target_id}`.
    pub async fn delete_overwrite(
        &self,
        channel_id: &ChannelId,
        kind: &str,
        target_id: &str,
    ) -> Result<(), CoreError> {
        let path = format!(
            "/v1/channels/{}/overwrites/{}/{}",
            percent_encode_segment(channel_id.as_str()),
            percent_encode_segment(kind),
            percent_encode_segment(target_id)
        );
        self.json_ok::<()>(Method::DELETE, &path, None).await
    }

    /// `POST /v1/dms`.
    pub async fn create_dm(&self, request: &CreateDmRequest) -> Result<Channel, CoreError> {
        self.json(Method::POST, "/v1/dms", Some(request)).await
    }

    // ---- friends & blocks -------------------------------------------------

    /// `GET /v1/friends`.
    pub async fn friends(&self) -> Result<FriendsResponse, CoreError> {
        self.json::<FriendsResponse, ()>(Method::GET, "/v1/friends", None)
            .await
    }

    /// `POST /v1/friends`.
    pub async fn add_friend(
        &self,
        request: &AddFriendRequest,
    ) -> Result<FriendsResponse, CoreError> {
        self.json(Method::POST, "/v1/friends", Some(request)).await
    }

    /// `DELETE /v1/friends/{user_id}`.
    pub async fn remove_friend(&self, user_id: &UserId) -> Result<(), CoreError> {
        let path = format!("/v1/friends/{}", percent_encode_segment(user_id.as_str()));
        self.json_ok::<()>(Method::DELETE, &path, None).await
    }

    /// `POST /v1/blocks`.
    pub async fn block_user(&self, request: &BlockUserRequest) -> Result<(), CoreError> {
        self.json_ok(Method::POST, "/v1/blocks", Some(request))
            .await
    }

    /// `DELETE /v1/blocks/{user_id}`.
    pub async fn unblock_user(&self, user_id: &UserId) -> Result<(), CoreError> {
        let path = format!("/v1/blocks/{}", percent_encode_segment(user_id.as_str()));
        self.json_ok::<()>(Method::DELETE, &path, None).await
    }

    // ---- messages ---------------------------------------------------------

    /// `GET /v1/channels/{channel_id}/messages?before=&limit=`.
    pub async fn messages(
        &self,
        channel_id: &ChannelId,
        before: Option<&MessageId>,
        limit: usize,
    ) -> Result<MessagePage, CoreError> {
        let path = messages_path(channel_id, before, limit);
        self.json::<MessagePage, ()>(Method::GET, &path, None).await
    }

    /// `POST /v1/channels/{channel_id}/messages`.
    pub async fn send_message(
        &self,
        channel_id: &ChannelId,
        request: &CreateMessageRequest,
    ) -> Result<Message, CoreError> {
        let path = format!(
            "/v1/channels/{}/messages",
            percent_encode_segment(channel_id.as_str())
        );
        self.json(Method::POST, &path, Some(request)).await
    }

    /// `PATCH /v1/messages/{message_id}`.
    pub async fn edit_message(
        &self,
        message_id: &MessageId,
        request: &EditMessageRequest,
    ) -> Result<Message, CoreError> {
        let path = format!(
            "/v1/messages/{}",
            percent_encode_segment(message_id.as_str())
        );
        self.json(Method::PATCH, &path, Some(request)).await
    }

    /// `DELETE /v1/messages/{message_id}`.
    pub async fn delete_message(&self, message_id: &MessageId) -> Result<(), CoreError> {
        let path = format!(
            "/v1/messages/{}",
            percent_encode_segment(message_id.as_str())
        );
        self.json_ok::<()>(Method::DELETE, &path, None).await
    }

    /// `POST /v1/messages/{message_id}/reactions`.
    pub async fn add_reaction(
        &self,
        message_id: &MessageId,
        request: &ReactionRequest,
    ) -> Result<Message, CoreError> {
        let path = format!(
            "/v1/messages/{}/reactions",
            percent_encode_segment(message_id.as_str())
        );
        self.json(Method::POST, &path, Some(request)).await
    }

    /// `DELETE /v1/messages/{message_id}/reactions/{emoji}`.
    pub async fn remove_reaction(
        &self,
        message_id: &MessageId,
        emoji: &str,
    ) -> Result<Message, CoreError> {
        let path = reaction_path(message_id, emoji);
        self.json::<Message, ()>(Method::DELETE, &path, None).await
    }

    /// `PUT /v1/channels/{channel_id}/read`.
    pub async fn mark_read(
        &self,
        channel_id: &ChannelId,
        request: &MarkReadRequest,
    ) -> Result<ReadState, CoreError> {
        let path = format!(
            "/v1/channels/{}/read",
            percent_encode_segment(channel_id.as_str())
        );
        self.json(Method::PUT, &path, Some(request)).await
    }

    /// `POST /v1/channels/{channel_id}/typing`.
    pub async fn typing(&self, channel_id: &ChannelId) -> Result<(), CoreError> {
        let path = format!(
            "/v1/channels/{}/typing",
            percent_encode_segment(channel_id.as_str())
        );
        self.json_ok(Method::POST, &path, Some(&serde_json::json!({})))
            .await
    }

    /// `POST /v1/sync` (upload messages that were sent over P2P backup).
    pub async fn sync(&self, request: &SyncRequest) -> Result<SyncResponse, CoreError> {
        self.json(Method::POST, "/v1/sync", Some(request)).await
    }

    // ---- files ------------------------------------------------------------

    /// `POST /v1/channels/{channel_id}/files` with raw bytes.
    pub async fn upload_file(
        &self,
        channel_id: &ChannelId,
        file_name: &str,
        content_type: &str,
        data: Vec<u8>,
    ) -> Result<Attachment, CoreError> {
        let path = format!(
            "/v1/channels/{}/files",
            percent_encode_segment(channel_id.as_str())
        );
        let body = RequestBody::Bytes {
            file_name: file_name.to_owned(),
            content_type: content_type.to_owned(),
            data,
        };
        let (_, bytes) = self.execute(Method::POST, &path, &body, true).await?;
        serde_json::from_slice(&bytes)
            .map_err(|e| CoreError::Protocol(format!("unexpected upload response: {e}")))
    }

    /// `GET /v1/attachments/{attachment_id}` returning raw bytes.
    pub async fn download_attachment(
        &self,
        attachment_id: &AttachmentId,
    ) -> Result<Vec<u8>, CoreError> {
        let path = format!(
            "/v1/attachments/{}",
            percent_encode_segment(attachment_id.as_str())
        );
        let (_, bytes) = self
            .execute(Method::GET, &path, &RequestBody::Empty, true)
            .await?;
        Ok(bytes)
    }

    // ---- voice ------------------------------------------------------------

    /// `POST /v1/channels/{channel_id}/voice`.
    pub async fn voice_join(
        &self,
        channel_id: &ChannelId,
    ) -> Result<VoiceTokenResponse, CoreError> {
        let path = format!(
            "/v1/channels/{}/voice",
            percent_encode_segment(channel_id.as_str())
        );
        let bytes = self
            .json_request::<()>(Method::POST, &path, None, true)
            .await?;
        serde_json::from_slice(&bytes)
            .map_err(|e| CoreError::Protocol(format!("unexpected voice response: {e}")))
    }

    /// `PATCH /v1/channels/{channel_id}/voice`.
    pub async fn voice_patch(
        &self,
        channel_id: &ChannelId,
        state: &VoiceSelfState,
    ) -> Result<(), CoreError> {
        let path = format!(
            "/v1/channels/{}/voice",
            percent_encode_segment(channel_id.as_str())
        );
        self.json_ok(Method::PATCH, &path, Some(state)).await
    }

    /// `DELETE /v1/channels/{channel_id}/voice`.
    pub async fn voice_leave(&self, channel_id: &ChannelId) -> Result<(), CoreError> {
        let path = format!(
            "/v1/channels/{}/voice",
            percent_encode_segment(channel_id.as_str())
        );
        self.json_ok::<()>(Method::DELETE, &path, None).await
    }

    // ---- usage / export ---------------------------------------------------

    /// `POST /v1/usage/report`.
    pub async fn usage_report(&self, report: &UsageReport) -> Result<UsageSummary, CoreError> {
        self.json(Method::POST, "/v1/usage/report", Some(report))
            .await
    }

    /// `GET /v1/usage`.
    pub async fn usage(&self) -> Result<UsageSummary, CoreError> {
        self.json::<UsageSummary, ()>(Method::GET, "/v1/usage", None)
            .await
    }

    /// `GET /v1/spaces/{space_id}/export` (owner only).
    pub async fn export_space(&self, space_id: &SpaceId) -> Result<ExportBundle, CoreError> {
        let path = format!(
            "/v1/spaces/{}/export",
            percent_encode_segment(space_id.as_str())
        );
        self.json::<ExportBundle, ()>(Method::GET, &path, None)
            .await
    }
}

/// True when an error is a quota/traffic limit signal that should switch to backup.
pub fn is_quota_error(err: &CoreError) -> bool {
    matches!(
        err.api_code(),
        Some(ErrorCode::QuotaExceeded) | Some(ErrorCode::RateLimited)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_are_built_and_encoded() {
        assert_eq!(
            api_url("https://x.dev/", "/v1/health"),
            "https://x.dev/v1/health"
        );
        assert_eq!(
            api_url("http://127.0.0.1:8787", "v1/health"),
            "http://127.0.0.1:8787/v1/health"
        );
        assert_eq!(
            messages_path(&ChannelId::new("ch 1"), None, 50),
            "/v1/channels/ch%201/messages?limit=50"
        );
        assert_eq!(
            messages_path(&ChannelId::new("c1"), Some(&MessageId::new("m1")), 25),
            "/v1/channels/c1/messages?before=m1&limit=25"
        );
        assert_eq!(
            reaction_path(&MessageId::new("m1"), "👍"),
            "/v1/messages/m1/reactions/%F0%9F%91%8D"
        );
    }

    #[test]
    fn api_errors_parse_and_fall_back() {
        let body = r#"{"error":{"code":"username_taken","message":"That username is taken."}}"#;
        let err = parse_api_error(409, body);
        assert_eq!(err.api_code(), Some(ErrorCode::UsernameTaken));
        assert_eq!(err.user_message(), "That username is taken.");
        assert!(is_quota_error(&parse_api_error(
            429,
            r#"{"error":{"code":"quota_exceeded","message":"quota"}}"#
        )));
        assert!(is_quota_error(&parse_api_error(
            429,
            r#"{"error":{"code":"rate_limited","message":"slow"}}"#
        )));
        assert!(!is_quota_error(&parse_api_error(400, "nope")));

        let plain = parse_api_error(502, "<html>bad gateway</html>");
        assert!(matches!(plain, CoreError::Http { status: 502, .. }));
        assert_eq!(plain.user_message(), "Server returned HTTP 502.");
    }
}
