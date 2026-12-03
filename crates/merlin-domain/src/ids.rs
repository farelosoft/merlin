use serde::{Deserialize, Serialize};
use std::fmt;

/// Id de sesión: ULID (ordenable por tiempo, único entre máquinas).
/// Se genera fuera del dominio (puerto `IdGen`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SessionId(ulid::Ulid);

impl SessionId {
    pub const fn from_ulid(u: ulid::Ulid) -> Self {
        Self(u)
    }
    pub const fn as_ulid(self) -> ulid::Ulid {
        self.0
    }
    /// Útil en tests y fakes: ids deterministas.
    pub const fn from_u128(n: u128) -> Self {
        Self(ulid::Ulid(n))
    }
}

impl fmt::Display for SessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::str::FromStr for SessionId {
    type Err = ulid::DecodeError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        ulid::Ulid::from_string(s).map(Self)
    }
}

macro_rules! seq_id {
    ($(#[$m:meta])* $name:ident, $prefix:literal) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(u32);

        impl $name {
            pub const fn new(n: u32) -> Self {
                Self(n)
            }
            pub const fn get(self) -> u32 {
                self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!($prefix, "{}"), self.0)
            }
        }
    };
}

seq_id!(
    /// Turno dentro de una sesión: secuencial desde 1.
    TurnId,
    "t"
);
seq_id!(
    /// Tool call dentro de una sesión: secuencial desde 1 (único en toda la sesión).
    ToolCallId,
    "c"
);
