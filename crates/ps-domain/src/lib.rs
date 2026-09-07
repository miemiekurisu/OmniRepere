use std::fmt;

macro_rules! define_id {
    ($(#[$doc:meta])* $name:ident, $prefix:literal) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(u64);

        impl $name {
            #[must_use]
            pub const fn new(raw: u64) -> Self {
                Self(raw)
            }

            #[must_use]
            pub const fn as_u64(self) -> u64 {
                self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!($prefix, ":{}"), self.0)
            }
        }
    };
}

define_id!(
    /// Stable identity of a physical/logical filesystem or business object.
    ObjectId,
    "obj"
);
define_id!(
    /// Stable identity of logical content shared by one or more objects.
    ContentId,
    "content"
);
define_id!(
    /// Stable identity of a searchable unit inside a content.
    SegmentId,
    "segment"
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_roundtrip() {
        let id = ObjectId::new(42);
        assert_eq!(id.as_u64(), 42);
        assert_eq!(ObjectId::new(id.as_u64()), id);
    }

    #[test]
    fn id_display_uses_prefix() {
        assert_eq!(ObjectId::new(1).to_string(), "obj:1");
        assert_eq!(ContentId::new(2).to_string(), "content:2");
        assert_eq!(SegmentId::new(3).to_string(), "segment:3");
    }

    #[test]
    fn id_equality_and_ordering() {
        assert_ne!(ObjectId::new(1), ObjectId::new(2));
        assert!(ObjectId::new(1) < ObjectId::new(2));
        assert_eq!(ObjectId::new(0), ObjectId::new(0));
    }

    #[test]
    fn id_max_value_is_representable() {
        let max = ObjectId::new(u64::MAX);
        assert_eq!(max.as_u64(), u64::MAX);
    }

    #[test]
    fn id_zero_is_valid() {
        assert_eq!(ContentId::new(0).as_u64(), 0);
    }

    #[test]
    fn ids_are_hashable_and_copyable() {
        use std::collections::HashSet;
        let mut set = HashSet::new();
        set.insert(SegmentId::new(7));
        let copy = SegmentId::new(7);
        assert!(set.contains(&copy));
        assert_eq!(copy, SegmentId::new(7));
    }
}
