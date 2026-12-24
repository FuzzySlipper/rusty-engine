use std::collections::BTreeMap;

use render_model::RenderHandle;

const LOCAL_HANDLE_BITS: u32 = 40;
const LOCAL_HANDLE_MASK: u64 = (1_u64 << LOCAL_HANDLE_BITS) - 1;

/// Compact namespaces let independent projection owners share one retained
/// scene without an ambient/global allocator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderHandleNamespace(u8);

impl RenderHandleNamespace {
    pub const VOXEL: Self = Self(2);
    pub const AUTHORED: Self = Self(3);
    pub const VOXEL_OBJECT: Self = Self(6);
    pub const HEIGHTFIELD: Self = Self(7);
    pub const WATER_SURFACE: Self = Self(8);
    pub const VEGETATION: Self = Self(9);
    pub const VOXEL_BODY: Self = Self(10);
    pub const VOXEL_BODY_MESH: Self = Self(11);
    pub const PLACE_WATER: Self = Self(12);

    pub const fn new(value: u8) -> Option<Self> {
        if value == 0 {
            None
        } else {
            Some(Self(value))
        }
    }

    pub const fn raw(self) -> u8 {
        self.0
    }
}

#[derive(Debug, Clone)]
pub struct StableHandleRegistry<K> {
    namespace: RenderHandleNamespace,
    next_local: u64,
    handles: BTreeMap<K, RenderHandle>,
}

impl<K: Ord> StableHandleRegistry<K> {
    pub fn new(namespace: RenderHandleNamespace) -> Self {
        Self {
            namespace,
            next_local: 1,
            handles: BTreeMap::new(),
        }
    }

    pub fn handle_of(&self, key: &K) -> Option<RenderHandle> {
        self.handles.get(key).copied()
    }

    pub fn len(&self) -> usize {
        self.handles.len()
    }

    pub fn is_empty(&self) -> bool {
        self.handles.is_empty()
    }

    pub(crate) fn remove(&mut self, key: &K) -> Option<RenderHandle> {
        self.handles.remove(key)
    }
}

impl<K: Ord + Clone> StableHandleRegistry<K> {
    /// The key's handle, a new one unless it has one. A namespace's 2^40
    /// handles outlast any run: a million a second for twelve days.
    pub(crate) fn allocate(&mut self, key: K) -> RenderHandle {
        if let Some(handle) = self.handles.get(&key) {
            return *handle;
        }
        assert!(
            self.next_local <= LOCAL_HANDLE_MASK,
            "render handle namespace {} is used up",
            self.namespace.raw()
        );
        let raw = (u64::from(self.namespace.raw()) << LOCAL_HANDLE_BITS) | self.next_local;
        self.next_local += 1;
        let handle = RenderHandle::new(raw);
        self.handles.insert(key, handle);
        handle
    }
}
