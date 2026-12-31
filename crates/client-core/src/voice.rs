//! Voice control state and view building.
//!
//! No audio capture, Opus codec or LiveKit native SDK is bundled in this crate. Cloud mode
//! acquires a LiveKit token through the Worker and pushes self-state updates (mute, deafen,
//! push-to-talk speaking, screen share) over REST so other clients see them; demo mode
//! simulates the whole call in-process.

use crate::state::{VoiceParticipantView, VoiceView};
use crate::util::color_for;
use blakevoicex_protocol::{
    ChannelId, User, UserId, VoiceParticipant, VoiceSelfState, VoiceTokenResponse,
};

/// Warning shown in cloud mode because the native media engine is not compiled in.
pub const NO_MEDIA_ENGINE_WARNING: &str =
    "LiveKit token acquired; native media engine is not enabled in this build";

/// Ephemeral LiveKit connection credentials kept strictly in memory for the native media engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoiceCredentials {
    /// Voice channel id associated with this token.
    pub channel_id: ChannelId,
    /// LiveKit WebSocket URL (`wss://...`).
    pub url: String,
    /// Short-lived LiveKit room JWT token.
    pub token: String,
}

/// Local voice session state (your own participation).
#[derive(Clone, Debug, Default)]
pub struct VoiceSession {
    /// Joined voice channel.
    pub channel_id: Option<ChannelId>,
    /// Microphone muted.
    pub muted: bool,
    /// Deafened.
    pub deafened: bool,
    /// Push-to-talk held.
    pub ptt_active: bool,
    /// Screen sharing active.
    pub screen_sharing: bool,
    /// Honest warning shown in the voice bar.
    pub warning: Option<String>,
    /// True for the in-process demo simulation.
    pub simulated: bool,
    /// Last token returned by `POST /v1/channels/{id}/voice` (kept in memory only).
    pub token: Option<VoiceTokenResponse>,
}

impl VoiceSession {
    /// True while connected to a voice channel.
    pub fn is_connected(&self) -> bool {
        self.channel_id.is_some()
    }

    /// The pushed self state.
    pub fn self_state(&self) -> VoiceSelfState {
        VoiceSelfState {
            muted: self.muted,
            deafened: self.deafened,
            speaking: self.speaking(),
            screen_sharing: self.screen_sharing,
        }
    }

    /// True when your microphone is transmitting (PTT held, not muted/deafened).
    pub fn speaking(&self) -> bool {
        self.ptt_active && !self.muted && !self.deafened
    }

    /// Join via a cloud LiveKit token (control-plane only).
    pub fn join_cloud(&mut self, channel_id: ChannelId, token: VoiceTokenResponse) {
        self.channel_id = Some(channel_id);
        self.muted = false;
        self.deafened = false;
        self.ptt_active = false;
        self.screen_sharing = false;
        self.simulated = false;
        self.warning = Some(NO_MEDIA_ENGINE_WARNING.to_owned());
        self.token = Some(token);
    }

    /// Join a simulated demo call.
    pub fn join_simulated(&mut self, channel_id: ChannelId) {
        self.channel_id = Some(channel_id);
        self.muted = false;
        self.deafened = false;
        self.ptt_active = false;
        self.screen_sharing = false;
        self.simulated = true;
        self.warning = None;
        self.token = None;
    }

    /// Leave the call and reset all flags.
    pub fn leave(&mut self) {
        *self = Self::default();
    }

    /// Set muted (returns true when the state changed while connected).
    pub fn set_muted(&mut self, muted: bool) -> bool {
        if !self.is_connected() || self.muted == muted {
            return false;
        }
        self.muted = muted;
        true
    }

    /// Set deafened.
    pub fn set_deafened(&mut self, deafened: bool) -> bool {
        if !self.is_connected() || self.deafened == deafened {
            return false;
        }
        self.deafened = deafened;
        true
    }

    /// Set push-to-talk.
    pub fn set_ptt(&mut self, active: bool) -> bool {
        if !self.is_connected() || self.ptt_active == active {
            return false;
        }
        self.ptt_active = active;
        true
    }

    /// Set screen sharing.
    pub fn set_screen_sharing(&mut self, active: bool) -> bool {
        if !self.is_connected() || self.screen_sharing == active {
            return false;
        }
        self.screen_sharing = active;
        true
    }

    /// Build the UI view from local state + remote participants in the same channel.
    pub fn build_view(
        &self,
        channel_name: Option<String>,
        remote: &[VoiceParticipant],
        me: Option<&User>,
        users: &[User],
    ) -> VoiceView {
        let connected = self.is_connected();
        if !connected {
            return VoiceView::default();
        }
        let me_id = me.map(|u| u.id.clone());
        let mut participants = Vec::new();
        if let Some(me) = me {
            participants.push(VoiceParticipantView {
                user_id: me.id.clone(),
                name: display_name(me),
                color: color_for(me.id.as_str()),
                muted: self.muted,
                deafened: self.deafened,
                speaking: self.speaking(),
                screen_sharing: self.screen_sharing,
                is_me: true,
            });
        }
        for p in remote {
            if Some(&p.user_id) == me_id.as_ref() {
                continue;
            }
            let user = users.iter().find(|u| u.id == p.user_id);
            let name = user
                .map(display_name)
                .unwrap_or_else(|| "Member".to_owned());
            let color = color_for(p.user_id.as_str());
            participants.push(VoiceParticipantView {
                user_id: p.user_id.clone(),
                name,
                color,
                muted: p.muted,
                deafened: p.deafened,
                speaking: p.speaking && !p.muted,
                screen_sharing: p.screen_sharing,
                is_me: false,
            });
        }
        VoiceView {
            connected: true,
            channel_id: self.channel_id.clone(),
            channel_name,
            muted: self.muted,
            deafened: self.deafened,
            ptt_active: self.ptt_active,
            screen_sharing: self.screen_sharing,
            participants,
            warning: self.warning.clone(),
            simulated: self.simulated,
        }
    }
}

fn display_name(user: &User) -> String {
    user.display_name
        .clone()
        .unwrap_or_else(|| user.username.clone())
}

/// True when `user_id` is listed as a participant (helper for voice state events).
pub fn participants_include(participants: &[VoiceParticipant], user_id: &UserId) -> bool {
    participants.iter().any(|p| &p.user_id == user_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use blakevoicex_protocol::VoiceSessionId;

    fn user(id: &str, name: &str) -> User {
        User {
            id: UserId::new(id),
            username: name.to_owned(),
            display_name: Some(name.to_owned()),
            created_at: 1,
        }
    }

    #[test]
    fn simulated_voice_flags_and_view() {
        let me = user("u_me", "Mikey");
        let maya = user("u_maya", "Maya");
        let channel = ChannelId::new("ch_lounge");
        let mut session = VoiceSession::default();
        assert!(!session.set_muted(true)); // ignored while disconnected
        session.join_simulated(channel.clone());
        assert!(session.is_connected());
        assert!(session.simulated);

        assert!(session.set_ptt(true));
        assert!(session.speaking());
        session.set_muted(true);
        assert!(!session.speaking()); // muted overrides PTT
        assert!(session.set_deafened(true));
        let state = session.self_state();
        assert!(state.muted && state.deafened && !state.speaking);
        assert!(session.set_screen_sharing(true));

        let remote = vec![VoiceParticipant {
            user_id: maya.id.clone(),
            muted: false,
            deafened: false,
            speaking: true,
            screen_sharing: false,
            joined_at: 1,
            session_id: Some(VoiceSessionId::new("s1")),
        }];
        let view = session.build_view(
            Some("Lounge".to_owned()),
            &remote,
            Some(&me),
            &[me.clone(), maya.clone()],
        );
        assert!(view.connected);
        assert!(view.simulated);
        assert_eq!(view.channel_name.as_deref(), Some("Lounge"));
        assert_eq!(view.participants.len(), 2);
        assert!(view.participants[0].is_me);
        assert!(view.participants[0].muted);
        assert!(!view.participants[0].speaking);
        assert!(view.participants[0].screen_sharing);
        assert!(!view.participants[1].is_me);
        assert!(view.participants[1].speaking);

        session.leave();
        assert!(!session.is_connected());
        assert_eq!(
            session.build_view(None, &remote, Some(&me), &[]),
            VoiceView::default()
        );
    }

    #[test]
    fn cloud_join_reports_honest_warning() {
        let mut session = VoiceSession::default();
        session.join_cloud(
            ChannelId::new("v1"),
            VoiceTokenResponse {
                url: "wss://livekit.example".into(),
                room: "voice-v1".into(),
                token: "jwt".into(),
                identity: "u1".into(),
                expires_at: 0,
                can_publish: true,
                can_share_screen: true,
            },
        );
        assert!(!session.simulated);
        assert_eq!(session.warning.as_deref(), Some(NO_MEDIA_ENGINE_WARNING));
        assert!(participants_include(&[], &UserId::new("x")) == false);
    }
}
