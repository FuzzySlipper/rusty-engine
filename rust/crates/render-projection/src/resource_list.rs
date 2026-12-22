//! A catalog list whose entries are found by id: adding or removing one
//! entry costs that entry, not a pass over the list.

use std::{
    collections::{BTreeMap, HashMap},
    ops::Deref,
    sync::Arc,
};

use render_model::{
    AnimatedMeshAsset, PartsRigAsset, RenderMaterialDescriptor, ShaderDescriptor,
    SpriteAtlasDescriptor, StaticMeshAsset, TextureDescriptor,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A catalog entry's id.
pub trait CatalogEntry {
    fn catalog_id(&self) -> &str;
}

impl CatalogEntry for RenderMaterialDescriptor {
    fn catalog_id(&self) -> &str {
        &self.id
    }
}

impl CatalogEntry for TextureDescriptor {
    fn catalog_id(&self) -> &str {
        &self.id
    }
}

impl CatalogEntry for ShaderDescriptor {
    fn catalog_id(&self) -> &str {
        &self.id
    }
}

impl CatalogEntry for SpriteAtlasDescriptor {
    fn catalog_id(&self) -> &str {
        &self.id
    }
}

impl CatalogEntry for Arc<StaticMeshAsset> {
    fn catalog_id(&self) -> &str {
        &self.asset
    }
}

impl CatalogEntry for Arc<PartsRigAsset> {
    fn catalog_id(&self) -> &str {
        &self.id
    }
}

impl CatalogEntry for Arc<AnimatedMeshAsset> {
    fn catalog_id(&self) -> &str {
        &self.asset
    }
}

/// Catalog entries in a list, each id's position indexed. Removal moves the
/// last entry into the gap, so the order is not insertion order; the
/// projection reads entries by id. The list remembers what changed since
/// the projection last took it, so that reconciles only those entries.
#[derive(Debug, Clone)]
pub struct ResourceList<T> {
    entries: Vec<T>,
    positions: HashMap<String, usize>,
    /// Each changed id, and the entry the projection last took for it.
    changed: BTreeMap<String, Option<T>>,
}

impl<T> Default for ResourceList<T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            positions: HashMap::new(),
            changed: BTreeMap::new(),
        }
    }
}

impl<T: CatalogEntry + Clone> ResourceList<T> {
    /// Adds an entry, or replaces the entry with the same id.
    pub fn push(&mut self, entry: T) {
        let id = entry.catalog_id().to_owned();
        let previous = match self.positions.get(&id) {
            Some(position) => Some(std::mem::replace(&mut self.entries[*position], entry)),
            None => {
                self.positions.insert(id.clone(), self.entries.len());
                self.entries.push(entry);
                None
            }
        };
        self.changed.entry(id).or_insert(previous);
    }

    pub fn get(&self, id: &str) -> Option<&T> {
        self.positions
            .get(id)
            .map(|position| &self.entries[*position])
    }

    /// The entry with this id, to change in place. Its id must not change.
    pub fn get_mut(&mut self, id: &str) -> Option<&mut T> {
        let position = *self.positions.get(id)?;
        let entry = &mut self.entries[position];
        if !self.changed.contains_key(id) {
            self.changed.insert(id.to_owned(), Some(entry.clone()));
        }
        Some(entry)
    }

    pub fn contains(&self, id: &str) -> bool {
        self.positions.contains_key(id)
    }

    /// Whether the list held it.
    pub fn remove(&mut self, id: &str) -> bool {
        let Some(position) = self.positions.remove(id) else {
            return false;
        };
        let entry = self.entries.swap_remove(position);
        if let Some(moved) = self.entries.get(position) {
            self.positions
                .insert(moved.catalog_id().to_owned(), position);
        }
        self.changed.entry(id.to_owned()).or_insert(Some(entry));
        true
    }

    /// The ids whose entries differ from those last taken, in id order,
    /// each with whether one was.
    pub(crate) fn take_changes(&mut self, same: impl Fn(&T, &T) -> bool) -> Vec<(String, bool)> {
        std::mem::take(&mut self.changed)
            .into_iter()
            .filter(|(id, previous)| match (previous, self.get(id)) {
                (None, None) => false,
                (Some(previous), Some(entry)) => !same(previous, entry),
                _ => true,
            })
            .map(|(id, previous)| (id, previous.is_some()))
            .collect()
    }

    /// Whether the projection holds an entry with this id.
    pub(crate) fn is_taken(&self, id: &str) -> bool {
        match self.changed.get(id) {
            Some(previous) => previous.is_some(),
            None => self.contains(id),
        }
    }

    /// The projection holds this entry as it is.
    pub(crate) fn set_taken(&mut self, id: &str) {
        self.changed.remove(id);
    }

    /// Every entry is new to a projection that holds none.
    pub(crate) fn mark_new(&mut self) {
        self.changed = self.positions.keys().map(|id| (id.clone(), None)).collect();
    }
}

impl<T> Deref for ResourceList<T> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        &self.entries
    }
}

impl<T: PartialEq> PartialEq for ResourceList<T> {
    fn eq(&self, other: &Self) -> bool {
        self.entries == other.entries
    }
}

impl<T: CatalogEntry + Clone> Extend<T> for ResourceList<T> {
    fn extend<I: IntoIterator<Item = T>>(&mut self, entries: I) {
        for entry in entries {
            self.push(entry);
        }
    }
}

impl<T: CatalogEntry + Clone> FromIterator<T> for ResourceList<T> {
    fn from_iter<I: IntoIterator<Item = T>>(entries: I) -> Self {
        let mut list = Self::default();
        list.extend(entries);
        list
    }
}

impl<T: CatalogEntry + Clone> From<Vec<T>> for ResourceList<T> {
    /// A later entry with the same id replaces an earlier one.
    fn from(entries: Vec<T>) -> Self {
        entries.into_iter().collect()
    }
}

impl<'a, T> IntoIterator for &'a ResourceList<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.entries.iter()
    }
}

impl<T: Serialize> Serialize for ResourceList<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.entries.serialize(serializer)
    }
}

impl<'de, T: Deserialize<'de> + CatalogEntry + Clone> Deserialize<'de> for ResourceList<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Vec::<T>::deserialize(deserializer).map(Self::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shader(id: &str) -> ShaderDescriptor {
        ShaderDescriptor {
            id: id.to_owned(),
            path: "shaders/a.wgsl".to_owned(),
            source: String::new(),
            keywords: Vec::new(),
        }
    }

    #[test]
    fn entries_are_found_and_removed_by_id() {
        let mut list: ResourceList<ShaderDescriptor> =
            ["a", "b", "c", "d"].into_iter().map(shader).collect();
        assert!(list.remove("b"));
        assert!(!list.remove("b"));
        // The last entry moved into the gap and is still found.
        assert_eq!(list.get("d").map(|entry| entry.id.as_str()), Some("d"));
        assert_eq!(list.len(), 3);
        list.remove("d");
        list.push(shader("e"));
        let mut ids: Vec<_> = list.iter().map(|entry| entry.id.as_str()).collect();
        ids.sort_unstable();
        assert_eq!(ids, ["a", "c", "e"]);
        assert!(["a", "c", "e"]
            .iter()
            .all(|id| list.get(id).is_some_and(|entry| entry.id == *id)));
    }

    #[test]
    fn a_pushed_id_replaces_its_entry_and_changes_are_remembered() {
        let mut list: ResourceList<ShaderDescriptor> =
            vec![shader("a"), shader("b"), shader("a")].into();
        assert_eq!(list.len(), 2, "a later entry replaces an earlier one");
        let ids = |list: &mut ResourceList<ShaderDescriptor>| list.take_changes(|a, b| a == b);
        assert_eq!(
            ids(&mut list),
            [("a".to_owned(), false), ("b".to_owned(), false)]
        );
        assert_eq!(ids(&mut list), []);
        let mut replaced = shader("b");
        replaced.path = "shaders/b.wgsl".to_owned();
        list.push(replaced);
        assert_eq!(list.len(), 2);
        assert_eq!(list.get("b").unwrap().path, "shaders/b.wgsl");
        list.remove("a");
        list.get_mut("missing");
        assert_eq!(
            ids(&mut list),
            [("a".to_owned(), true), ("b".to_owned(), true)]
        );
        // Changed and changed back, or added and removed, is no change.
        let path = std::mem::take(&mut list.get_mut("b").unwrap().path);
        list.get_mut("b").unwrap().path = path;
        list.push(shader("c"));
        list.remove("c");
        assert_eq!(ids(&mut list), []);
    }
}
