//! Permission bit set and deterministic computation shared by client and server.
//!
//! The client may compute permissions to hide controls it knows are unavailable. The Worker
//! must always recompute and enforce them again on every request.

use crate::ids::{RoleId, UserId};
use serde::{Deserialize, Serialize};
use std::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign, BitXor, Not};

/// A `u64` permission bit set.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Permissions(pub u64);

impl Permissions {
    pub const NONE: Self = Self(0);
    pub const VIEW: Self = Self(1 << 0);
    pub const SEND: Self = Self(1 << 1);
    pub const MANAGE_MESSAGES: Self = Self(1 << 2);
    pub const CONNECT: Self = Self(1 << 3);
    pub const SPEAK: Self = Self(1 << 4);
    pub const SHARE_SCREEN: Self = Self(1 << 5);
    pub const KICK: Self = Self(1 << 6);
    pub const BAN: Self = Self(1 << 7);
    pub const MANAGE_CHANNELS: Self = Self(1 << 8);
    pub const ADMINISTRATOR: Self = Self(1 << 9);

    /// Every defined bit.
    pub const ALL: Self = Self(0b11_1111_1111);

    /// Role preset for an ordinary member.
    pub const fn member_default() -> Self {
        Self(Self::VIEW.0 | Self::SEND.0 | Self::CONNECT.0 | Self::SPEAK.0 | Self::SHARE_SCREEN.0)
    }

    /// Role preset for a moderator.
    pub const fn moderator_default() -> Self {
        Self(Self::member_default().0 | Self::MANAGE_MESSAGES.0 | Self::KICK.0)
    }

    /// Every permission including administrator.
    pub const fn all() -> Self {
        Self::ALL
    }

    pub const fn bits(self) -> u64 {
        self.0
    }

    pub const fn from_bits(bits: u64) -> Self {
        Self(bits & Self::ALL.0)
    }

    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub const fn intersects(self, other: Self) -> bool {
        (self.0 & other.0) != 0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub const fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }
}

impl BitOr for Permissions {
    type Output = Self;
    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}
impl BitOrAssign for Permissions {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}
impl BitAnd for Permissions {
    type Output = Self;
    fn bitand(self, rhs: Self) -> Self::Output {
        Self(self.0 & rhs.0)
    }
}
impl BitAndAssign for Permissions {
    fn bitand_assign(&mut self, rhs: Self) {
        self.0 &= rhs.0;
    }
}
impl BitXor for Permissions {
    type Output = Self;
    fn bitxor(self, rhs: Self) -> Self::Output {
        Self((self.0 ^ rhs.0) & Self::ALL.0)
    }
}
impl Not for Permissions {
    type Output = Self;
    fn not(self) -> Self::Output {
        Self(!self.0 & Self::ALL.0)
    }
}

/// Who a channel overwrite applies to.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum OverwriteTarget {
    Role(RoleId),
    User(UserId),
}

impl OverwriteTarget {
    pub fn kind_str(&self) -> &'static str {
        match self {
            Self::Role(_) => "role",
            Self::User(_) => "user",
        }
    }

    pub fn id_str(&self) -> &str {
        match self {
            Self::Role(id) => id.as_str(),
            Self::User(id) => id.as_str(),
        }
    }

    pub fn from_kind_and_id(kind: &str, id: &str) -> Option<Self> {
        match kind {
            "role" => Some(Self::Role(RoleId::new(id))),
            "user" => Some(Self::User(UserId::new(id))),
            _ => None,
        }
    }
}

/// A channel permission overwrite.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionOverwrite {
    pub target: OverwriteTarget,
    pub allow: Permissions,
    pub deny: Permissions,
}

/// Compute effective permissions.
///
/// Order matters and mirrors Discord-like resolution:
/// 1. Start from the member's role base permissions.
/// 2. The space owner and any role carrying `ADMINISTRATOR` get every permission.
/// 3. Apply overwrites in order (callers should pass `@everyone`/default role overwrites first,
///    other role overwrites next, and the member-specific overwrite last).
/// 4. Overwrites can never grant `ADMINISTRATOR`.
pub fn compute_permissions(
    base: Permissions,
    is_owner: bool,
    overwrites: &[PermissionOverwrite],
) -> Permissions {
    if is_owner || base.contains(Permissions::ADMINISTRATOR) {
        return Permissions::ALL;
    }

    let mut effective = base & !Permissions::ADMINISTRATOR;
    for overwrite in overwrites {
        let allow = overwrite.allow & !Permissions::ADMINISTRATOR & Permissions::ALL;
        let deny = overwrite.deny & !Permissions::ADMINISTRATOR & Permissions::ALL;
        effective = (effective & !deny) | allow;
    }
    effective & Permissions::ALL
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ow(target: OverwriteTarget, allow: Permissions, deny: Permissions) -> PermissionOverwrite {
        PermissionOverwrite {
            target,
            allow,
            deny,
        }
    }

    #[test]
    fn bit_layout_is_stable() {
        assert_eq!(Permissions::VIEW.bits(), 1);
        assert_eq!(Permissions::SEND.bits(), 2);
        assert_eq!(Permissions::ADMINISTRATOR.bits(), 1 << 9);
        assert_eq!(Permissions::ALL.bits(), 0b11_1111_1111);
    }

    #[test]
    fn owner_and_admin_get_everything() {
        assert_eq!(
            compute_permissions(Permissions::NONE, true, &[]),
            Permissions::ALL
        );
        assert_eq!(
            compute_permissions(Permissions::ADMINISTRATOR, false, &[]),
            Permissions::ALL
        );
    }

    #[test]
    fn role_overwrite_denies_then_user_overwrite_allows() {
        let role = OverwriteTarget::Role(RoleId::new("r1"));
        let user = OverwriteTarget::User(UserId::new("u1"));
        let overwrites = vec![
            ow(role, Permissions::NONE, Permissions::SEND),
            ow(user, Permissions::SEND, Permissions::NONE),
        ];
        let base = Permissions::VIEW | Permissions::SEND;
        let effective = compute_permissions(base, false, &overwrites);
        assert!(effective.contains(Permissions::VIEW));
        assert!(effective.contains(Permissions::SEND));
    }

    #[test]
    fn overwrites_cannot_grant_admin() {
        let user = OverwriteTarget::User(UserId::new("u1"));
        let effective = compute_permissions(
            Permissions::VIEW,
            false,
            &[ow(user, Permissions::ALL, Permissions::NONE)],
        );
        assert!(!effective.contains(Permissions::ADMINISTRATOR));
        assert!(effective.contains(Permissions::BAN));
    }

    #[test]
    fn unknown_high_bits_are_masked_off() {
        let base = Permissions(1u64 << 63 | Permissions::VIEW.0);
        let effective = compute_permissions(base, false, &[]);
        assert_eq!(effective, Permissions::VIEW);
    }

    #[test]
    fn overwrite_target_round_trips_via_strings() {
        let target = OverwriteTarget::User(UserId::new("abc"));
        assert_eq!(target.kind_str(), "user");
        assert_eq!(target.id_str(), "abc");
        assert_eq!(
            OverwriteTarget::from_kind_and_id("user", "abc"),
            Some(target)
        );
        assert_eq!(OverwriteTarget::from_kind_and_id("everyone", "abc"), None);
    }
}
