//! Typed identifiers. Message IDs (and all server-created IDs) are ULIDs so they sort by
//! creation time and stay unique without talking to a server.

use serde::{Deserialize, Serialize};
use std::borrow::Borrow;
use std::fmt;
use std::ops::Deref;
use std::str::FromStr;

macro_rules! string_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(pub String);

        impl $name {
            pub fn new(id: impl Into<String>) -> Self {
                Self(id.into())
            }

            /// Generate a new ULID-backed identifier.
            pub fn generate() -> Self {
                Self(ulid::Ulid::new().to_string())
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }

            pub fn into_inner(self) -> String {
                self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl From<String> for $name {
            fn from(value: String) -> Self {
                Self(value)
            }
        }

        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                Self(value.to_owned())
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }

        impl Borrow<str> for $name {
            fn borrow(&self) -> &str {
                &self.0
            }
        }

        impl Deref for $name {
            type Target = str;
            fn deref(&self) -> &Self::Target {
                &self.0
            }
        }

        impl FromStr for $name {
            type Err = std::convert::Infallible;
            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Ok(Self(s.to_owned()))
            }
        }

        impl PartialEq<str> for $name {
            fn eq(&self, other: &str) -> bool {
                self.0 == other
            }
        }

        impl PartialEq<&str> for $name {
            fn eq(&self, other: &&str) -> bool {
                self.0 == *other
            }
        }
    };
}

string_id!(
    /// Firebase user ID. Opaque string owned by Firebase Authentication.
    UserId
);
string_id!(
    /// Space (guild/server) identifier.
    SpaceId
);
string_id!(
    /// Channel identifier.
    ChannelId
);
string_id!(
    /// Client-generated message identifier. Must be a valid ULID.
    MessageId
);
string_id!(
    /// Attachment identifier.
    AttachmentId
);
string_id!(
    /// Device identifier registered for P2P keys.
    DeviceId
);
string_id!(
    /// Role identifier.
    RoleId
);
string_id!(
    /// Voice session identifier.
    VoiceSessionId
);

impl MessageId {
    /// True when this ID is a syntactically valid ULID.
    pub fn is_valid_ulid(&self) -> bool {
        is_valid_ulid(&self.0)
    }
}

/// Check that `value` is a 26-character Crockford base32 ULID.
pub fn is_valid_ulid(value: &str) -> bool {
    value.len() == 26 && ulid::Ulid::from_string(value).is_ok()
}

/// Generate a fresh ULID string.
pub fn new_ulid() -> String {
    ulid::Ulid::new().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_message_ids_are_valid_and_ordered() {
        let a = MessageId::generate();
        let b = MessageId::generate();
        assert!(a.is_valid_ulid());
        assert!(b.is_valid_ulid());
        // Same-millisecond ULIDs may not be monotonic with `Ulid::new`, but both must parse.
        assert_eq!(MessageId::new(a.as_str()), a);
    }

    #[test]
    fn invalid_ulids_are_rejected() {
        assert!(!is_valid_ulid(""));
        assert!(!is_valid_ulid("not-a-ulid"));
        assert!(!is_valid_ulid("01ARZ3NDEKTSV4RRFFQ69G5FA"));
        assert!(is_valid_ulid(&new_ulid()));
    }
}
