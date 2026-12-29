use std::fmt;

use bevy::prelude::Reflect;
use serde::{Deserialize, Serialize};

macro_rules! define_id {
    ($name:ident, $inner:ty, $prefix:literal) => {
        #[derive(
            Debug,
            Default,
            Clone,
            Copy,
            PartialEq,
            Eq,
            PartialOrd,
            Ord,
            Hash,
            Serialize,
            Deserialize,
            Reflect,
        )]
        #[serde(transparent)]
        pub struct $name(pub $inner);

        impl $name {
            #[must_use]
            pub const fn new(value: $inner) -> Self {
                Self(value)
            }

            #[must_use]
            pub const fn raw(self) -> $inner {
                self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}{}", $prefix, self.0)
            }
        }
    };
}

define_id!(EntityId, u64, "ent#");
define_id!(ZoneId, u32, "zone#");
define_id!(TransportId, u32, "tr#");
define_id!(SessionId, u64, "sess#");
define_id!(CharacterId, u64, "char#");
define_id!(OwnershipEpoch, u64, "epoch#");
define_id!(Tick, u64, "tick#");

impl OwnershipEpoch {
    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}

impl Tick {
    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0.saturating_add(1))
    }
}
