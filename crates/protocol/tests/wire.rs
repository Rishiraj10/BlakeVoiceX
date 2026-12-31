//! Round-trip tests for every REST and gateway message shape.

use blakevoicex_protocol::*;

fn sample_user(id: &str) -> User {
    User {
        id: UserId::new(id),
        username: format!("user_{id}"),
        display_name: Some("Sample User".into()),
        created_at: 1_700_000_000_000,
    }
}

fn sample_message() -> Message {
    Message {
        id: MessageId::new("01ARZ3NDEKTSV4RRFFQ69G5FAV"),
        channel_id: ChannelId::new("01ARZ3NDEKTSV4RRFFQ69G5FAW"),
        author_id: UserId::new("u1"),
        text: "hello **world** 👍\nsecond line".into(),
        reply_to: Some(MessageId::new("01ARZ3NDEKTSV4RRFFQ69G5FAA")),
        created_at: 1_700_000_000_123,
        edited_at: None,
        signature: Some("c2lnbmF0dXJl".into()),
        attachments: vec![Attachment {
            id: AttachmentId::new("att1"),
            channel_id: ChannelId::new("01ARZ3NDEKTSV4RRFFQ69G5FAW"),
            message_id: Some(MessageId::new("01ARZ3NDEKTSV4RRFFQ69G5FAV")),
            name: "photo.png".into(),
            size: 12_345,
            content_type: "image/png".into(),
            created_at: 1_700_000_000_100,
        }],
        reactions: vec![ReactionGroup {
            emoji: "👍".into(),
            users: vec![UserId::new("u1"), UserId::new("u2")],
        }],
    }
}

fn sample_snapshot() -> Snapshot {
    let user = sample_user("u1");
    Snapshot {
        user: user.clone(),
        spaces: vec![Space {
            id: SpaceId::new("s1"),
            owner_id: user.id.clone(),
            name: "Test Space".into(),
            created_at: 1,
        }],
        channels: vec![Channel {
            id: ChannelId::new("01ARZ3NDEKTSV4RRFFQ69G5FAW"),
            space_id: Some(SpaceId::new("s1")),
            kind: ChannelKind::Text,
            name: "general".into(),
            topic: Some("Welcome".into()),
            position: 0,
            created_at: 1,
        }],
        members: vec![Member {
            space_id: SpaceId::new("s1"),
            user_id: user.id.clone(),
            role_id: RoleId::new("r1"),
            nickname: None,
            joined_at: 1,
        }],
        roles: vec![Role {
            id: RoleId::new("r1"),
            space_id: SpaceId::new("s1"),
            name: "Member".into(),
            permissions: Permissions::member_default(),
            position: 0,
            is_default: true,
        }],
        users: vec![user.clone(), sample_user("u2")],
        devices: vec![Device {
            id: DeviceId::new("d1"),
            user_id: user.id.clone(),
            public_key: "cHVibGljaw==".into(),
            name: "Laptop".into(),
            created_at: 1,
            last_seen_at: Some(2),
        }],
        read_states: vec![ReadState {
            user_id: user.id.clone(),
            channel_id: ChannelId::new("01ARZ3NDEKTSV4RRFFQ69G5FAW"),
            last_read_message_id: MessageId::new("01ARZ3NDEKTSV4RRFFQ69G5FAA"),
            updated_at: 2,
        }],
        presence: vec![Presence {
            user_id: user.id.clone(),
            status: PresenceStatus::Online,
            last_seen_at: Some(2),
        }],
        voice_states: vec![VoiceState {
            channel_id: ChannelId::new("v1"),
            participants: vec![VoiceParticipant {
                user_id: user.id.clone(),
                muted: false,
                deafened: false,
                speaking: true,
                screen_sharing: false,
                joined_at: 2,
                session_id: Some(VoiceSessionId::new("vs1")),
            }],
        }],
        transport: default_transport_modes(),
    }
}

#[test]
fn every_gateway_event_roundtrips_through_messagepack() {
    let ready = Ready {
        protocol_version: PROTOCOL_VERSION,
        min_supported_version: MIN_SUPPORTED_PROTOCOL_VERSION,
        session_id: "sess-1".into(),
        snapshot: sample_snapshot(),
        latest_seq: 42,
        replay_from_seq: Some(40),
        server_time: 1_700_000_000_000,
    };
    let events = vec![
        ServerEvent::Ready {
            ready: Box::new(ready),
        },
        ServerEvent::MessageCreatedOrUpdated {
            message: Box::new(sample_message()),
        },
        ServerEvent::MessageDeleted {
            channel_id: ChannelId::new("c1"),
            message_id: MessageId::new("m1"),
        },
        ServerEvent::Typing {
            channel_id: ChannelId::new("c1"),
            user_id: UserId::new("u1"),
            expires_at: 1_700_000_010_000,
        },
        ServerEvent::Presence {
            presence: Presence {
                user_id: UserId::new("u1"),
                status: PresenceStatus::DoNotDisturb,
                last_seen_at: None,
            },
        },
        ServerEvent::VoiceState {
            state: VoiceState {
                channel_id: ChannelId::new("v1"),
                participants: vec![],
            },
        },
        ServerEvent::TransportMode {
            mode: TransportMode {
                service: ServiceKind::Text,
                path: TransportPath::P2p,
                until: Some(1_700_086_400_000),
                reason: SwitchReason::UsageThreshold,
                detail: Some("80% of daily writes".into()),
            },
        },
        ServerEvent::ResyncRequired {
            reason: "event log gap".into(),
        },
    ];

    let mut frames = vec![GatewayFrame::ready(match &events[0] {
        ServerEvent::Ready { ready } => (**ready).clone(),
        _ => unreachable!(),
    })];
    for (i, event) in events.into_iter().skip(1).enumerate() {
        frames.push(GatewayFrame::typed(i as u64 + 1, event));
    }

    for frame in frames {
        let bytes = encode_gateway_frame(&frame).expect("encode");
        let decoded = decode_gateway_frame(&bytes).expect("decode");
        assert_eq!(
            frame, decoded,
            "frame roundtrip mismatch for {:?}",
            frame.seq
        );
    }
}

#[test]
fn message_json_omits_no_optional_fields_and_roundtrips() {
    let message = sample_message();
    let json = serde_json::to_string(&message).unwrap();
    let back: Message = serde_json::from_str(&json).unwrap();
    assert_eq!(message, back);
}

#[test]
fn defaults_allow_older_payloads_to_omit_optional_fields() {
    // Simulate an older sender that omits attachments, reactions, and signature.
    let minimal = r#"{
        "id":"01ARZ3NDEKTSV4RRFFQ69G5FAV",
        "channel_id":"c1",
        "author_id":"u1",
        "text":"hi",
        "created_at":123
    }"#;
    let msg: Message = serde_json::from_str(minimal).unwrap();
    assert!(msg.reply_to.is_none());
    assert!(msg.attachments.is_empty());
    assert!(msg.reactions.is_empty());
    assert!(msg.signature.is_none());
}

#[test]
fn transport_mode_json_is_snake_case() {
    let mode = TransportMode {
        service: ServiceKind::Voice,
        path: TransportPath::P2p,
        until: None,
        reason: SwitchReason::QuotaError,
        detail: None,
    };
    let v = serde_json::to_value(&mode).unwrap();
    assert_eq!(v["service"], "voice");
    assert_eq!(v["path"], "p2p");
    assert_eq!(v["reason"], "quota_error");
}

#[test]
fn overwrite_target_json_shape() {
    let target = OverwriteTarget::Role(RoleId::new("r1"));
    let v = serde_json::to_value(&target).unwrap();
    assert_eq!(v, serde_json::json!({"kind": "role", "id": "r1"}));
    let back: OverwriteTarget = serde_json::from_value(v).unwrap();
    assert_eq!(back, target);
}

#[test]
fn signing_payload_changes_when_signed_fields_change() {
    let base = sample_message();
    let payload = message_signing_payload(&base);
    let mut edited = base.clone();
    edited.text.push('!');
    assert_ne!(payload, message_signing_payload(&edited));
    // Non-signed fields (reactions) do not affect the payload.
    let mut reacted = base.clone();
    reacted.reactions.clear();
    assert_eq!(payload, message_signing_payload(&reacted));
}
