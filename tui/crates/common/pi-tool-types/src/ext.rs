//! In-memory, type-keyed extension storage.
use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::fmt;

// Type-erased, clone-able value stored in the Extensions map.
struct Entry {
    data: Box<dyn Any + Send + Sync>,
    clone_fn: fn(&(dyn Any + Send + Sync)) -> Box<dyn Any + Send + Sync>,
}

impl Clone for Entry {
    fn clone(&self) -> Self {
        Self {
            data: (self.clone_fn)(self.data.as_ref()),
            clone_fn: self.clone_fn,
        }
    }
}


/// Clone-able, type-keyed storage for metadata.
#[derive(Default, Clone)]
pub struct Extensions {
    map: HashMap<TypeId, Entry>,
}

impl Extensions {
    pub(crate) fn new() -> Self {
        Self::default()
    }







}

// Extensions are runtime-only metadata, not part of serialized identity.
impl PartialEq for Extensions {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for Extensions {}

impl fmt::Debug for Extensions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Extensions")
            .field("len", &self.map.len())
            .finish()
    }
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {}
