//! Product objects projected through Engine-owned retained renderer state.
//!
//! A product names stable object identities and admitted appearance
//! identities. The projector keeps each object's last projected values and
//! turns a batch of changed objects into renderer operations for those objects
//! only. A complete snapshot is an adapter over the same path.

use std::collections::{btree_map::Entry, BTreeMap, BTreeSet};
use std::sync::Arc;

use render_model::{
    LightDescriptor, RenderDiff, RenderFrameDiff, RenderHandle, RenderLayer, RenderMetadata,
    ShaderDescriptor, ShadowCasting, TextureDescriptor, Transform,
};
use serde::Deserialize;

use crate::appearance::{
    append_deformation, append_material_parameters, append_node_updates, check_references,
    create_node, light_kind, note_appearance_references, requires_recreate, resource_diffs,
    MissingReference, NodeUpdate, NodeValues,
};
use crate::{
    Appearance, AppearanceProjectionError, AppearanceResources, JointAttachmentProblem,
    RenderHandleNamespace, StableHandleRegistry,
};

/// Admitted Engine content available to a trusted product runtime.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuntimeAppearanceCatalog {
    #[serde(default)]
    pub resources: AppearanceResources,
    /// Shared with the retained objects that show them.
    pub appearances: BTreeMap<String, Arc<Appearance>>,
}

/// The complete current fact for one product object.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RuntimeAppearanceFact<'a> {
    pub object_id: u64,
    pub parent_object_id: Option<u64>,
    pub appearance: &'a str,
    pub transform: Transform,
    pub visible: bool,
    pub layer: RenderLayer,
    /// Whether the object's parts cast shadows.
    pub shadow_casting: ShadowCasting,
    /// A joint of the parent's animated mesh that this object follows; its
    /// transform is then relative to that joint.
    pub joint: Option<&'a str>,
}

/// The complete current fact for one runtime light. Light identities are a
/// separate key space from object identities. The caller admits `light`
/// valid; the projector does not check it again.
#[derive(Debug, Clone, PartialEq)]
pub struct RuntimeLightFact {
    pub light_id: u64,
    pub parent_object_id: Option<u64>,
    pub light: LightDescriptor,
}

#[derive(Debug, Clone)]
struct RetainedObject {
    parent: Option<u64>,
    appearance_id: String,
    /// The appearance as last projected; the catalog entry may since have changed.
    appearance: Arc<Appearance>,
    transform: Transform,
    visible: bool,
    layer: RenderLayer,
    shadow_casting: ShadowCasting,
    joint: Option<String>,
}

impl RetainedObject {
    fn values(&self) -> NodeValues<'_> {
        NodeValues {
            appearance: &self.appearance,
            transform: self.transform,
            visible: self.visible,
            layer: self.layer,
            shadow_casting: self.shadow_casting,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum RetainedKey {
    Object(u64),
    Light(u64),
}

/// An object's values after a change, borrowed from the facts or the catalog.
#[derive(Clone, Copy)]
struct NextObject<'a> {
    parent: Option<u64>,
    appearance_id: &'a str,
    appearance: &'a Arc<Appearance>,
    transform: Transform,
    visible: bool,
    layer: RenderLayer,
    shadow_casting: ShadowCasting,
    joint: Option<&'a str>,
}

/// An object's values after a change, ready to be put in place.
struct ObjectChange {
    parent: Option<u64>,
    /// None when a retained object keeps its appearance identity.
    appearance_id: Option<String>,
    appearance: Arc<Appearance>,
    transform: Transform,
    visible: bool,
    layer: RenderLayer,
    shadow_casting: ShadowCasting,
    joint: Option<String>,
}

enum Change<T> {
    Remove,
    Put(T),
}

/// A retained object that only moves, or shows or hides.
struct Move {
    id: u64,
    transform: Transform,
    visible: bool,
}

/// Engine-owned retained objects, lights and resources for one product runtime.
#[derive(Debug, Clone)]
pub struct RuntimeAppearanceProjector {
    catalog: RuntimeAppearanceCatalog,
    registry: StableHandleRegistry<RetainedKey>,
    objects: BTreeMap<u64, RetainedObject>,
    lights: BTreeMap<u64, RuntimeLightFact>,
    /// Retained objects and lights under each parent object.
    children: BTreeMap<u64, BTreeSet<RetainedKey>>,
    /// Retained objects showing each appearance identity.
    users: BTreeMap<String, BTreeSet<u64>>,
    /// Whether the catalog's resources may have changed since the last
    /// projection.
    resources_dirty: bool,
    /// Appearance identities changed in the catalog since the last projection.
    dirty_appearances: BTreeSet<String>,
    /// Objects given a new renderer handle or another appearance since the
    /// caller last took them.
    reshown: BTreeSet<u64>,
    /// Names projections made that it does not hold, since the caller last
    /// took them.
    missing: Vec<MissingReference>,
    /// Objects whose last fact named an appearance the catalog does not
    /// hold, and that appearance: noted once, not at every republish.
    left_out: BTreeMap<u64, String>,
    /// Per appearance, the names its objects were last noted missing: noted
    /// again only when that set changes, not at each change of the
    /// appearance's values.
    noted: BTreeMap<String, BTreeSet<String>>,
}

fn set_left_out(left_out: &mut BTreeMap<u64, String>, object: u64, appearance: Option<&str>) {
    match appearance {
        Some(appearance) => left_out.insert(object, appearance.to_owned()),
        None => left_out.remove(&object),
    };
}

impl RuntimeAppearanceProjector {
    pub fn new(mut catalog: RuntimeAppearanceCatalog) -> Self {
        // The projection holds none of the catalog yet.
        catalog.resources.mark_new();
        Self {
            catalog,
            registry: StableHandleRegistry::new(RenderHandleNamespace::AUTHORED),
            objects: BTreeMap::new(),
            lights: BTreeMap::new(),
            children: BTreeMap::new(),
            users: BTreeMap::new(),
            resources_dirty: true,
            dirty_appearances: BTreeSet::new(),
            reshown: BTreeSet::new(),
            missing: Vec::new(),
            left_out: BTreeMap::new(),
            noted: BTreeMap::new(),
        }
    }

    /// Adds or replaces one appearance. Objects showing it change at the next
    /// projection.
    pub fn insert_appearance(
        &mut self,
        identity: String,
        appearance: Appearance,
    ) -> Option<Arc<Appearance>> {
        self.dirty_appearances.insert(identity.clone());
        self.catalog
            .appearances
            .insert(identity, Arc::new(appearance))
    }

    /// Removes one appearance. Objects still showing it keep what they
    /// showed; a later fact naming it is noted as an unknown appearance.
    pub fn remove_appearance(&mut self, identity: &str) -> Option<Arc<Appearance>> {
        self.noted.remove(identity);
        self.catalog.appearances.remove(identity)
    }

    pub fn appearance(&self, identity: &str) -> Option<&Appearance> {
        self.catalog.appearances.get(identity).map(Arc::as_ref)
    }

    /// Changes an appearance in place. Objects showing it change at the next
    /// projection.
    pub fn appearance_mut(&mut self, identity: &str) -> Option<&mut Appearance> {
        let appearance = self.catalog.appearances.get_mut(identity)?;
        self.dirty_appearances.insert(identity.to_owned());
        Some(Arc::make_mut(appearance))
    }

    /// How many retained objects show this appearance.
    pub fn appearance_users(&self, identity: &str) -> usize {
        self.users.get(identity).map_or(0, BTreeSet::len)
    }

    pub fn resources(&self) -> &AppearanceResources {
        &self.catalog.resources
    }

    /// Changes the resource catalog. The next projection defines, redefines
    /// or releases what changed. The caller keeps resources in use by
    /// retained objects.
    pub fn resources_mut(&mut self) -> &mut AppearanceResources {
        self.resources_dirty = true;
        &mut self.catalog.resources
    }

    /// Holds a texture its caller defines in the renderer itself, as if this
    /// projection had defined it: removing it from the catalog releases it
    /// at the next projection. Whether it was not yet held, so its
    /// definition is still to go out.
    pub fn hold_defined_texture(&mut self, texture: &TextureDescriptor) -> bool {
        let textures = &mut self.catalog.resources.textures;
        if textures.is_taken(&texture.id) {
            return false;
        }
        if !textures.contains(&texture.id) {
            textures.push(texture.clone());
        }
        textures.set_taken(&texture.id);
        true
    }

    /// Holds a shader its caller defines in the renderer itself, as
    /// [`Self::hold_defined_texture`] holds a texture.
    pub fn hold_defined_shader(&mut self, shader: &ShaderDescriptor) -> bool {
        let shaders = &mut self.catalog.resources.shaders;
        if shaders.is_taken(&shader.id) {
            return false;
        }
        if !shaders.contains(&shader.id) {
            shaders.push(shader.clone());
        }
        shaders.set_taken(&shader.id);
        true
    }

    /// Projects catalog and resource changes made since the last projection.
    pub fn reconcile(&mut self) -> Result<RenderFrameDiff, AppearanceProjectionError> {
        self.change(&[], &[], &[], &[])
    }

    /// Creates or updates the given objects and removes the given identities.
    /// Only these objects, and objects whose appearance or resources changed,
    /// are examined. Removing an absent object does nothing. Failure changes
    /// nothing.
    pub fn apply(
        &mut self,
        facts: &[RuntimeAppearanceFact<'_>],
        removals: &[u64],
    ) -> Result<RenderFrameDiff, AppearanceProjectionError> {
        self.change(facts, removals, &[], &[])
    }

    /// Makes the given facts the complete object set: a thin adapter over
    /// [`Self::apply`] that removes every retained object the facts omit.
    pub fn project(
        &mut self,
        facts: &[RuntimeAppearanceFact<'_>],
    ) -> Result<RenderFrameDiff, AppearanceProjectionError> {
        let removals = self.omitted_objects(facts);
        self.apply(facts, &removals)
    }

    /// [`Self::apply`] (or, with no removal list, [`Self::project`]) and
    /// [`Self::apply_lights`] as one batch, validated against the state after
    /// both: a light may name a parent object created in the same batch, and
    /// a removed object's lights may be removed with it.
    pub fn change_with_lights(
        &mut self,
        facts: &[RuntimeAppearanceFact<'_>],
        removals: Option<&[u64]>,
        light_facts: &[RuntimeLightFact],
        light_removals: &[u64],
    ) -> Result<RenderFrameDiff, AppearanceProjectionError> {
        match removals {
            Some(removals) => self.change(facts, removals, light_facts, light_removals),
            None => {
                let removals = self.omitted_objects(facts);
                self.change(facts, &removals, light_facts, light_removals)
            }
        }
    }

    /// Retained and left-out objects that `facts`, taken as the complete
    /// object set, omit.
    fn omitted_objects(&self, facts: &[RuntimeAppearanceFact<'_>]) -> Vec<u64> {
        let mut present: Vec<u64> = facts.iter().map(|fact| fact.object_id).collect();
        present.sort_unstable();
        self.objects
            .keys()
            .chain(self.left_out.keys())
            .copied()
            .filter(|id| present.binary_search(id).is_err())
            .collect()
    }

    /// Creates or updates the given lights and removes the given light identities.
    pub fn apply_lights(
        &mut self,
        facts: &[RuntimeLightFact],
        removals: &[u64],
    ) -> Result<RenderFrameDiff, AppearanceProjectionError> {
        self.change(&[], &[], facts, removals)
    }

    /// The names projected since the last call that the projection does
    /// not hold, each drawn with the renderer's fallback.
    pub fn take_missing_references(&mut self) -> Vec<MissingReference> {
        std::mem::take(&mut self.missing)
    }

    /// The objects created or recreated, each with a new renderer handle,
    /// and those given another appearance, since the last call.
    pub fn take_reshown_objects(&mut self) -> BTreeSet<u64> {
        std::mem::take(&mut self.reshown)
    }

    pub fn object_handle(&self, object_id: u64) -> Option<RenderHandle> {
        self.registry.handle_of(&RetainedKey::Object(object_id))
    }

    /// The appearance identity a retained object shows.
    pub fn object_appearance(&self, object_id: u64) -> Option<&str> {
        self.objects
            .get(&object_id)
            .map(|object| object.appearance_id.as_str())
    }

    /// A retained object's published transform and the appearance it was
    /// last projected with.
    pub fn object_projection(&self, object_id: u64) -> Option<(Transform, &Appearance)> {
        self.objects
            .get(&object_id)
            .map(|object| (object.transform, object.appearance.as_ref()))
    }

    /// A retained object's transform under each of its parents, the outermost
    /// first and its own last: together they place it in the scene. A parent's
    /// joint is not counted.
    pub fn object_frames(&self, object_id: u64) -> Option<Vec<Transform>> {
        let mut frames = Vec::new();
        let mut next = Some(object_id);
        while let Some(id) = next {
            let object = self.objects.get(&id)?;
            frames.push(object.transform);
            next = object.parent;
        }
        frames.reverse();
        Some(frames)
    }

    /// The joint a retained object follows.
    pub fn object_joint(&self, object_id: u64) -> Option<&str> {
        self.objects.get(&object_id)?.joint.as_deref()
    }

    pub fn retained_objects(&self) -> usize {
        self.objects.len()
    }

    pub fn retained_lights(&self) -> usize {
        self.lights.len()
    }

    /// Works out what changes and checks its parents, then brings the
    /// retained resources up to the catalog's changes and commits. Only the
    /// check can refuse, and nothing has changed by then.
    fn change(
        &mut self,
        facts: &[RuntimeAppearanceFact<'_>],
        removals: &[u64],
        light_facts: &[RuntimeLightFact],
        light_removals: &[u64],
    ) -> Result<RenderFrameDiff, AppearanceProjectionError> {
        let objects = &self.objects;

        // Collect the objects that change: removals, facts that differ from
        // the retained values, and users of appearances changed in the catalog.
        // An object named more than once takes its last fact, and a fact
        // wins over a removal.
        // An appearance is resolved for an object's last fact only.
        let mut changes: BTreeMap<u64, Change<NextObject<'_>>> = BTreeMap::new();
        // What only moves needs nothing worked out, and most of a crowd's
        // facts only move. They are taken while the facts come in the order
        // of their identities, so none is named twice here.
        let mut moves: Vec<Move> = Vec::with_capacity(facts.len());
        let mut highest = None;
        let mut unknown: BTreeMap<u64, &str> = BTreeMap::new();
        for id in removals {
            if objects.contains_key(id) {
                changes.insert(*id, Change::Remove);
            }
        }
        for fact in facts {
            let id = fact.object_id;
            let ascends = highest.is_none_or(|highest| id > highest);
            if ascends {
                highest = Some(id);
            } else if let Ok(at) = moves.binary_search_by_key(&id, |moved| moved.id) {
                moves.remove(at);
            }
            let Some(appearance) = self.catalog.appearances.get(fact.appearance) else {
                // Left out: a new object is not created and a retained one
                // stays as it was. A removal queued for it still goes ahead.
                if matches!(changes.get(&id), Some(Change::Put(_))) {
                    changes.remove(&id);
                }
                unknown.insert(id, fact.appearance);
                continue;
            };
            unknown.remove(&id);
            let next = NextObject {
                parent: fact.parent_object_id,
                appearance_id: fact.appearance,
                appearance,
                transform: fact.transform,
                visible: fact.visible,
                layer: fact.layer,
                shadow_casting: fact.shadow_casting,
                joint: fact.joint,
            };
            if let Some(previous) = objects.get(&id) {
                if stays(previous, &next, &self.dirty_appearances) {
                    changes.remove(&id);
                    let still =
                        previous.transform == next.transform && previous.visible == next.visible;
                    if still {
                        continue;
                    }
                    // A joint its parent lacks is noted at each change, and a
                    // sprite's change has a form of its own.
                    let sprite = matches!(
                        **appearance,
                        Appearance::Sprite { .. } | Appearance::SpriteBatch { .. }
                    );
                    if ascends && next.joint.is_none() && !sprite {
                        moves.push(Move {
                            id,
                            transform: next.transform,
                            visible: next.visible,
                        });
                        continue;
                    }
                }
            }
            changes.insert(id, Change::Put(next));
        }
        // A new object left out takes the objects and lights it parents in
        // this change with it, silently: its note covers them. A retained
        // object given a left-out parent stays as it was.
        let mut absent: BTreeSet<u64> = unknown
            .keys()
            .filter(|id| !objects.contains_key(id))
            .copied()
            .collect();
        while !absent.is_empty() {
            let following: Vec<u64> = changes
                .iter()
                .filter_map(|(id, change)| match change {
                    Change::Put(next)
                        if next.parent.is_some_and(|parent| absent.contains(&parent)) =>
                    {
                        Some(*id)
                    }
                    _ => None,
                })
                .collect();
            if following.is_empty() {
                break;
            }
            for id in following {
                changes.remove(&id);
                if !objects.contains_key(&id) {
                    absent.insert(id);
                }
            }
        }
        // Objects still showing an appearance the catalog no longer holds.
        let mut kept: Vec<(u64, &str)> = Vec::new();
        for identity in &self.dirty_appearances {
            for id in self.users.get(identity).into_iter().flatten() {
                if changes.contains_key(id) {
                    continue;
                }
                let previous = &objects[id];
                let Some(appearance) = self.catalog.appearances.get(identity) else {
                    kept.push((*id, identity));
                    continue;
                };
                if !same_appearance(appearance, &previous.appearance) {
                    changes.insert(
                        *id,
                        Change::Put(NextObject {
                            parent: previous.parent,
                            appearance_id: &previous.appearance_id,
                            appearance,
                            transform: previous.transform,
                            visible: previous.visible,
                            layer: previous.layer,
                            shadow_casting: previous.shadow_casting,
                            joint: previous.joint.as_deref(),
                        }),
                    );
                }
            }
        }

        let mut light_changes: BTreeMap<u64, Change<&RuntimeLightFact>> = BTreeMap::new();
        for id in light_removals {
            if self.lights.contains_key(id) {
                light_changes.insert(*id, Change::Remove);
            }
        }
        for fact in light_facts {
            let id = fact.light_id;
            if fact
                .parent_object_id
                .is_some_and(|parent| absent.contains(&parent))
            {
                // Its parent is left out: it waits with it.
                continue;
            }
            if self.lights.get(&id) != Some(fact) {
                light_changes.insert(id, Change::Put(fact));
            } else {
                light_changes.remove(&id);
            }
        }

        let next_parent = |id: u64| -> Option<Option<u64>> {
            match changes.get(&id) {
                Some(Change::Remove) => None,
                Some(Change::Put(next)) => Some(next.parent),
                None => objects.get(&id).map(|object| object.parent),
            }
        };
        let next_appearance = |id: u64| -> Option<&Appearance> {
            match changes.get(&id) {
                Some(Change::Remove) => None,
                Some(Change::Put(next)) => Some(next.appearance.as_ref()),
                None => objects.get(&id).map(|object| object.appearance.as_ref()),
            }
        };

        // Check every change's parents against the state after the whole batch.
        for (id, change) in &changes {
            let id = *id;
            match change {
                Change::Put(next) => {
                    let Some(parent) = next.parent else {
                        continue;
                    };
                    if next_parent(parent).is_none() {
                        return Err(AppearanceProjectionError::MissingParent { id, parent });
                    }
                    if objects
                        .get(&id)
                        .is_none_or(|previous| previous.parent != next.parent)
                    {
                        let mut cursor = Some(parent);
                        let mut steps = 0_usize;
                        while let Some(ancestor) = cursor {
                            steps += 1;
                            if ancestor == id || steps > objects.len() + changes.len() {
                                return Err(AppearanceProjectionError::ParentCycle { id });
                            }
                            cursor = next_parent(ancestor).flatten();
                        }
                    }
                }
                Change::Remove => {
                    for key in self.children.get(&id).into_iter().flatten() {
                        match *key {
                            RetainedKey::Object(child) => {
                                if next_parent(child).is_some_and(|parent| parent == Some(id)) {
                                    return Err(AppearanceProjectionError::MissingParent {
                                        id: child,
                                        parent: id,
                                    });
                                }
                            }
                            RetainedKey::Light(light) => {
                                let reparented = match light_changes.get(&light) {
                                    Some(Change::Remove) => true,
                                    Some(Change::Put(fact)) => fact.parent_object_id != Some(id),
                                    None => false,
                                };
                                if !reparented {
                                    return Err(AppearanceProjectionError::MissingLightParent {
                                        id: light,
                                        parent: id,
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }
        for (id, change) in &light_changes {
            let Change::Put(fact) = change else {
                continue;
            };
            let id = *id;
            if let Some(parent) = fact.parent_object_id {
                if next_parent(parent).is_none() {
                    return Err(AppearanceProjectionError::MissingLightParent { id, parent });
                }
            }
        }

        // Nothing refuses from here on.
        let update = self.resources_dirty.then(|| {
            let update = self.catalog.resources.take_changes();
            check_references(&update, &self.catalog.resources, &mut self.missing);
            update
        });
        self.resources_dirty = false;
        let resources = &self.catalog.resources;
        // An object whose last fact names a known appearance, or that is
        // removed and not named again, is no longer left out.
        if !self.left_out.is_empty() {
            for id in facts
                .iter()
                .map(|fact| fact.object_id)
                .chain(removals.iter().copied())
            {
                if !unknown.contains_key(&id) {
                    set_left_out(&mut self.left_out, id, None);
                }
            }
        }
        // Noted when an object first names it, not at each republish.
        for (object, appearance) in &unknown {
            if matches!(changes.get(object), Some(Change::Remove)) {
                set_left_out(&mut self.left_out, *object, None);
                continue;
            }
            if self.left_out.get(object).map(String::as_str) == Some(*appearance) {
                continue;
            }
            set_left_out(&mut self.left_out, *object, Some(appearance));
            self.missing.push(MissingReference::Appearance {
                object: *object,
                appearance: (*appearance).to_owned(),
            });
        }
        for (object, appearance) in kept {
            if self.left_out.get(&object).map(String::as_str) != Some(appearance) {
                set_left_out(&mut self.left_out, object, Some(appearance));
                self.missing.push(MissingReference::Appearance {
                    object,
                    appearance: appearance.to_owned(),
                });
            }
        }
        for (id, change) in &changes {
            let id = *id;
            let Change::Put(next) = change else {
                continue;
            };
            let previous = objects.get(&id);
            let appearance_changed = previous.is_none_or(|previous| {
                previous.appearance_id != next.appearance_id
                    || !same_appearance(&previous.appearance, next.appearance)
            });
            if appearance_changed {
                // Noted once per appearance and set of missing names:
                // an appearance whose values change every update
                // does not note again each time.
                let mut found = Vec::new();
                note_appearance_references(id, next.appearance, resources, &mut found);
                let names: BTreeSet<String> = found
                    .iter()
                    .map(|missing| missing.name().to_owned())
                    .collect();
                let same = match self.noted.get(next.appearance_id) {
                    Some(noted) => *noted == names,
                    None => names.is_empty(),
                };
                if !same {
                    let key = next.appearance_id.to_owned();
                    if names.is_empty() {
                        self.noted.remove(&key);
                    } else {
                        self.noted.insert(key, names);
                    }
                    self.missing.extend(found);
                }
            }
            if let Some(joint) = next.joint {
                self.missing.extend(missing_joint(
                    id,
                    joint,
                    next.parent,
                    next.parent.and_then(next_appearance),
                    resources,
                ));
            }
            if appearance_changed && previous.is_some() {
                // Attached children that stay put are noted if their
                // joint has gone.
                for key in self.children.get(&id).into_iter().flatten() {
                    let RetainedKey::Object(child) = *key else {
                        continue;
                    };
                    if changes.contains_key(&child) {
                        continue;
                    }
                    if let Some(joint) = objects[&child].joint.as_deref() {
                        self.missing.extend(missing_joint(
                            child,
                            joint,
                            Some(id),
                            Some(next.appearance),
                            resources,
                        ));
                    }
                }
            }
        }

        // A structural change, or a redefined mesh, needs a new renderer
        // object. The renderer removes a destroyed object's children with it,
        // so every retained descendant is recreated too.
        let mut recreate = BTreeSet::new();
        if let Some(update) = &update {
            let static_meshes = update.redefined_static_meshes(resources);
            let animated_meshes = update.redefined_animated_meshes(resources);
            if !static_meshes.is_empty() || !animated_meshes.is_empty() {
                for id in objects.keys() {
                    let redefined = match next_appearance(*id) {
                        Some(Appearance::StaticMesh { asset, .. }) => static_meshes.contains(asset),
                        Some(Appearance::AnimatedMesh { asset, .. }) => {
                            animated_meshes.contains(asset)
                        }
                        _ => false,
                    };
                    if redefined {
                        recreate.insert(*id);
                    }
                }
            }
        }
        for (id, change) in &changes {
            if let (Change::Put(next), Some(previous)) = (change, objects.get(id)) {
                if previous.parent != next.parent
                    || previous.layer != next.layer
                    || previous.shadow_casting != next.shadow_casting
                    || requires_recreate(&previous.appearance, next.appearance)
                {
                    recreate.insert(*id);
                }
            }
        }
        let mut recreate_lights = BTreeSet::new();
        let mut pending: Vec<u64> = recreate.iter().copied().collect();
        while let Some(id) = pending.pop() {
            for key in self.children.get(&id).into_iter().flatten() {
                match *key {
                    RetainedKey::Object(child) => {
                        if next_parent(child).is_some() && recreate.insert(child) {
                            pending.push(child);
                        }
                    }
                    RetainedKey::Light(light) => {
                        recreate_lights.insert(light);
                    }
                }
            }
        }
        for (id, change) in &light_changes {
            match (change, self.lights.get(id)) {
                (Change::Put(fact), Some(previous))
                    if previous.parent_object_id != fact.parent_object_id
                        || light_kind(&previous.light) != light_kind(&fact.light) =>
                {
                    recreate_lights.insert(*id);
                }
                (Change::Remove, _) => {
                    recreate_lights.remove(id);
                }
                _ => {}
            }
        }

        let created: Vec<u64> = changes
            .iter()
            .filter(|(id, change)| matches!(change, Change::Put(_)) && !objects.contains_key(id))
            .map(|(id, _)| *id)
            .chain(recreate.iter().copied())
            .collect();
        let created_lights: Vec<u64> = light_changes
            .iter()
            .filter(|(id, change)| {
                matches!(change, Change::Put(_)) && !self.lights.contains_key(id)
            })
            .map(|(id, _)| *id)
            .chain(recreate_lights.iter().copied())
            .collect();
        // Renderer operations for retained handles. Lights go before the
        // objects they hang from, children before parents.
        let handle = |key| {
            self.registry
                .handle_of(&key)
                .expect("a retained object or light has a handle")
        };
        let mut operations = Vec::new();
        for (id, change) in &light_changes {
            if matches!(change, Change::Remove) || recreate_lights.contains(id) {
                operations.push(RenderDiff::Destroy {
                    handle: handle(RetainedKey::Light(*id)),
                });
            }
        }
        for id in &recreate_lights {
            if !light_changes.contains_key(id) {
                operations.push(RenderDiff::Destroy {
                    handle: handle(RetainedKey::Light(*id)),
                });
            }
        }
        let mut destroyed: Vec<u64> = changes
            .iter()
            .filter(|(_, change)| matches!(change, Change::Remove))
            .map(|(id, _)| *id)
            .chain(recreate.iter().copied())
            .collect();
        destroyed.sort_by_key(|id| std::cmp::Reverse(depth(*id, |id| objects.get(&id)?.parent)));
        for id in &destroyed {
            operations.push(RenderDiff::Destroy {
                handle: handle(RetainedKey::Object(*id)),
            });
        }
        // A redefined definition cannot replace a live instance: dependents
        // are destroyed above and created again below.
        if let Some(update) = &update {
            operations.extend(resource_diffs(update, resources));
        }
        let mut joints = Vec::new();
        for (id, change) in &changes {
            let (Change::Put(next), Some(previous)) = (change, objects.get(id)) else {
                continue;
            };
            if recreate.contains(id) {
                continue;
            }
            let object = handle(RetainedKey::Object(*id));
            append_node_updates(
                &mut operations,
                object,
                &previous.appearance,
                next.appearance,
                NodeUpdate {
                    transform: (previous.transform != next.transform).then_some(next.transform),
                    visible: (previous.visible != next.visible).then_some(next.visible),
                    metadata: (previous.appearance_id != next.appearance_id)
                        .then(|| object_metadata(*id, next.appearance_id)),
                },
            );
            if previous.joint.as_deref() != next.joint {
                joints.push(RenderDiff::SetParentJoint {
                    handle: object,
                    joint: next.joint.map(str::to_owned),
                });
            }
        }
        let mut light_updates = Vec::new();
        for (id, change) in &light_changes {
            if let Change::Put(fact) = change {
                if self.lights.contains_key(id) && !recreate_lights.contains(id) {
                    light_updates.push(RenderDiff::UpdateLight {
                        handle: handle(RetainedKey::Light(*id)),
                        light: fact.light.clone(),
                    });
                }
            }
        }

        operations.reserve(moves.len());
        for moved in &moves {
            if recreate.contains(&moved.id) {
                continue;
            }
            let previous = &objects[&moved.id];
            operations.push(RenderDiff::Update {
                handle: handle(RetainedKey::Object(moved.id)),
                transform: (previous.transform != moved.transform).then_some(moved.transform),
                material: None,
                visible: (previous.visible != moved.visible).then_some(moved.visible),
                metadata: None,
            });
        }

        // Commit.
        let object_changes: Vec<(u64, Change<ObjectChange>)> = changes
            .into_iter()
            .map(|(id, change)| match change {
                Change::Remove => (id, Change::Remove),
                Change::Put(next) => {
                    let kept = objects
                        .get(&id)
                        .is_some_and(|previous| previous.appearance_id == next.appearance_id);
                    (
                        id,
                        Change::Put(ObjectChange {
                            parent: next.parent,
                            appearance_id: (!kept).then(|| next.appearance_id.to_owned()),
                            appearance: next.appearance.clone(),
                            transform: next.transform,
                            visible: next.visible,
                            layer: next.layer,
                            shadow_casting: next.shadow_casting,
                            joint: next.joint.map(str::to_owned),
                        }),
                    )
                }
            })
            .collect();
        let light_changes: Vec<(u64, Change<RuntimeLightFact>)> = light_changes
            .into_iter()
            .map(|(id, change)| match change {
                Change::Remove => (id, Change::Remove),
                Change::Put(fact) => (id, Change::Put(fact.clone())),
            })
            .collect();
        self.dirty_appearances.clear();
        for id in &destroyed {
            self.registry.remove(&RetainedKey::Object(*id));
        }
        for (id, change) in &light_changes {
            if matches!(change, Change::Remove) {
                self.registry.remove(&RetainedKey::Light(*id));
            }
        }
        for id in &recreate_lights {
            self.registry.remove(&RetainedKey::Light(*id));
        }
        for moved in moves {
            let object = self.objects.get_mut(&moved.id);
            let object = object.expect("only a retained object moves");
            object.transform = moved.transform;
            object.visible = moved.visible;
        }
        for (id, change) in object_changes {
            self.commit_object(id, change);
        }
        for (id, change) in light_changes {
            self.commit_light(id, change);
        }

        self.reshown.extend(&created);
        let mut created = created;
        created.sort_by_key(|id| (depth(*id, |id| self.objects.get(&id)?.parent), *id));
        for id in created {
            let object = &self.objects[&id];
            let handle = self.registry.allocate(RetainedKey::Object(id));
            let parent = object.parent.map(|parent| {
                self.registry
                    .handle_of(&RetainedKey::Object(parent))
                    .expect("a parent is created before its children")
            });
            operations.push(create_node(
                handle,
                parent,
                object.values(),
                object_metadata(id, &object.appearance_id),
            ));
            if let Appearance::AnimatedMesh {
                material_parameters,
                ..
            }
            | Appearance::StaticMesh {
                material_parameters,
                ..
            } = &object.values().appearance
            {
                append_material_parameters(
                    &mut operations,
                    handle,
                    &BTreeMap::new(),
                    material_parameters,
                );
            }
            if let Appearance::StaticMesh { deformed, .. } = &object.values().appearance {
                append_deformation(&mut operations, handle, None, deformed.as_ref());
            }
            if let Some(joint) = &object.joint {
                joints.push(RenderDiff::SetParentJoint {
                    handle,
                    joint: Some(joint.clone()),
                });
            }
        }
        operations.extend(joints);
        for id in created_lights {
            let fact = &self.lights[&id];
            let handle = self.registry.allocate(RetainedKey::Light(id));
            let parent = fact.parent_object_id.map(|parent| {
                self.registry
                    .handle_of(&RetainedKey::Object(parent))
                    .expect("a light's parent exists")
            });
            operations.push(RenderDiff::CreateLight {
                handle,
                parent,
                light: fact.light.clone(),
            });
        }
        operations.extend(light_updates);
        Ok(RenderFrameDiff { ops: operations })
    }

    fn commit_object(&mut self, id: u64, change: Change<ObjectChange>) {
        let key = RetainedKey::Object(id);
        let next = match change {
            Change::Remove => {
                if let Some(previous) = self.objects.remove(&id) {
                    unlink(&mut self.users, &previous.appearance_id, &id);
                    if let Some(parent) = previous.parent {
                        unlink(&mut self.children, &parent, &key);
                    }
                }
                return;
            }
            Change::Put(next) => next,
        };
        let previous_parent = self.objects.get(&id).and_then(|object| object.parent);
        if previous_parent != next.parent {
            if let Some(parent) = previous_parent {
                unlink(&mut self.children, &parent, &key);
            }
            if let Some(parent) = next.parent {
                link(&mut self.children, parent, key);
            }
        }
        if let Some(identity) = &next.appearance_id {
            if let Some(object) = self.objects.get(&id) {
                unlink(&mut self.users, &object.appearance_id, &id);
                self.reshown.insert(id);
            }
            link(&mut self.users, identity.clone(), id);
        }
        match self.objects.entry(id) {
            Entry::Occupied(object) => {
                let object = object.into_mut();
                object.parent = next.parent;
                if let Some(identity) = next.appearance_id {
                    object.appearance_id = identity;
                }
                object.appearance = next.appearance;
                object.transform = next.transform;
                object.visible = next.visible;
                object.layer = next.layer;
                object.shadow_casting = next.shadow_casting;
                object.joint = next.joint;
            }
            Entry::Vacant(place) => {
                place.insert(RetainedObject {
                    parent: next.parent,
                    appearance_id: next
                        .appearance_id
                        .expect("a new object's change names its appearance"),
                    appearance: next.appearance,
                    transform: next.transform,
                    visible: next.visible,
                    layer: next.layer,
                    shadow_casting: next.shadow_casting,
                    joint: next.joint,
                });
            }
        }
    }

    fn commit_light(&mut self, id: u64, change: Change<RuntimeLightFact>) {
        let parent = match &change {
            Change::Remove => None,
            Change::Put(fact) => fact.parent_object_id,
        };
        let previous = match change {
            Change::Remove => self.lights.remove(&id),
            Change::Put(fact) => self.lights.insert(id, fact),
        };
        let previous_parent = previous.and_then(|light| light.parent_object_id);
        if previous_parent != parent {
            if let Some(old) = previous_parent {
                unlink(&mut self.children, &old, &RetainedKey::Light(id));
            }
            if let Some(parent) = parent {
                link(&mut self.children, parent, RetainedKey::Light(id));
            }
        }
    }
}

/// Whether an object keeps its place in the scene and what it shows: at most
/// it moves, or shows or hides.
fn stays(
    previous: &RetainedObject,
    next: &NextObject<'_>,
    dirty_appearances: &BTreeSet<String>,
) -> bool {
    previous.parent == next.parent
        && previous.appearance_id == next.appearance_id
        && previous.layer == next.layer
        && previous.shadow_casting == next.shadow_casting
        && previous.joint.as_deref() == next.joint
        && (!dirty_appearances.contains(next.appearance_id)
            || same_appearance(&previous.appearance, next.appearance))
}

/// Whether two appearances are one, or hold the same values.
fn same_appearance(a: &Arc<Appearance>, b: &Arc<Appearance>) -> bool {
    Arc::ptr_eq(a, b) || a == b
}

fn depth(id: u64, parent: impl Fn(u64) -> Option<u64>) -> usize {
    let mut result = 0;
    let mut cursor = parent(id);
    while let Some(ancestor) = cursor {
        result += 1;
        cursor = parent(ancestor);
    }
    result
}

fn object_metadata(object_id: u64, appearance: &str) -> RenderMetadata {
    RenderMetadata {
        source_entity: Some(object_id),
        source_scene_node: None,
        tags: Vec::new(),
        label: Some(appearance.to_owned()),
    }
}

/// Why object `id` cannot follow `joint`, if it cannot: the renderer and
/// the pose evaluation then hang it at its parent's origin, and take the
/// joint once the parent's rig has it.
fn missing_joint(
    id: u64,
    joint: &str,
    parent: Option<u64>,
    parent_appearance: Option<&Appearance>,
    resources: &AppearanceResources,
) -> Option<MissingReference> {
    let problem = if parent.is_none() {
        JointAttachmentProblem::NoParent
    } else if let Some(Appearance::AnimatedMesh { asset, .. }) = parent_appearance {
        let found = resources
            .animated_meshes
            .get(asset)
            .and_then(|mesh| mesh.rig.as_ref())
            .is_some_and(|rig| rig.joints.iter().any(|candidate| candidate.id == joint));
        if found {
            return None;
        }
        JointAttachmentProblem::MissingJoint
    } else {
        JointAttachmentProblem::ParentNotAnimated
    };
    Some(MissingReference::Joint {
        object: id,
        joint: joint.to_owned(),
        problem,
    })
}

fn link<K: Ord, V: Ord>(index: &mut BTreeMap<K, BTreeSet<V>>, key: K, value: V) {
    index.entry(key).or_default().insert(value);
}

fn unlink<K, V, Q>(index: &mut BTreeMap<K, BTreeSet<V>>, key: &Q, value: &V)
where
    K: Ord + std::borrow::Borrow<Q>,
    V: Ord,
    Q: Ord + ?Sized,
{
    if let Some(values) = index.get_mut(key) {
        values.remove(value);
        if values.is_empty() {
            index.remove(key);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use render_model::{
        AnimatedMeshAsset, AnimatedMeshRuntimeFormat, AnimationClipDescriptor, AnimationRigJoint,
        AnimationRigSignature, Geometry, LightShadowIntent, Material, MaterialInstanceParameters,
        MeshAttribute, MeshAttributeKind, MeshAttributeName, MeshBoundsDescriptor,
        MeshBufferLayout, MeshCollisionPolicy, MeshGroupDescriptor, MeshIndexWidth,
        MeshMaterialSlot, MeshPayloadDescriptor, MeshPayloadSource, MeshProvenance,
        RenderMaterialDescriptor, StaticMeshAsset,
    };

    use super::*;

    const CUBE: &str = "appearance/cube";
    const SPHERE: &str = "appearance/sphere";
    const MESH: &str = "appearance/mesh";
    const BODY: &str = "appearance/body";

    fn texture(id: &str) -> render_model::TextureDescriptor {
        render_model::TextureDescriptor {
            id: id.to_owned(),
            width: 1,
            height: 1,
            filter: render_model::TextureFilter::Nearest,
            wrap: render_model::TextureWrap::Repeat,
            identity: None,
            version: 1,
            payload: None,
            deferred: false,
        }
    }

    fn textured(id: &str, texture: &str) -> RenderMaterialDescriptor {
        RenderMaterialDescriptor {
            id: id.to_owned(),
            texture: Some(texture.to_owned()),
            ..material()
        }
    }

    #[test]
    fn a_missing_texture_is_noted_and_the_material_is_still_defined() {
        let mut projector = RuntimeAppearanceProjector::new(RuntimeAppearanceCatalog::default());
        projector
            .resources_mut()
            .materials
            .push(textured("material/unresolved", "texture/absent"));
        let ops = projector
            .reconcile()
            .expect("a material naming nothing")
            .ops;
        assert!(ops.iter().any(|op| matches!(op,
            RenderDiff::DefineMaterial { material } if material.id == "material/unresolved")));
        assert_eq!(
            projector.take_missing_references(),
            [MissingReference::Texture {
                owner: "material/unresolved".to_owned(),
                texture: "texture/absent".to_owned(),
            }]
        );
        // Reported once: nothing changed since.
        assert!(projector.reconcile().unwrap().ops.is_empty());
        assert!(projector.take_missing_references().is_empty());

        // A texture removed while named is released.
        let mut projector = RuntimeAppearanceProjector::new(RuntimeAppearanceCatalog::default());
        projector
            .resources_mut()
            .textures
            .push(texture("texture/held"));
        projector
            .resources_mut()
            .materials
            .push(textured("material/holder", "texture/held"));
        projector.reconcile().expect("a texture and its material");
        projector.resources_mut().textures.remove("texture/held");
        assert_eq!(
            projector.reconcile().expect("released while named").ops,
            [RenderDiff::ReleaseTexture {
                id: "texture/held".to_owned()
            }]
        );
    }

    /// A texture or shader its caller defined itself is held as the
    /// projection's own: not defined again, and released when the catalog
    /// lets it go.
    #[test]
    fn a_held_defined_texture_or_shader_is_released_with_its_catalog_entry() {
        let mut projector = RuntimeAppearanceProjector::new(RuntimeAppearanceCatalog::default());
        assert!(projector.hold_defined_texture(&texture("texture/sky")));
        assert!(!projector.hold_defined_texture(&texture("texture/sky")));
        assert!(projector.reconcile().expect("held").ops.is_empty());
        projector.resources_mut().textures.remove("texture/sky");
        assert_eq!(
            projector.reconcile().expect("released").ops,
            [RenderDiff::ReleaseTexture {
                id: "texture/sky".to_owned()
            }]
        );
        assert!(projector.hold_defined_texture(&texture("texture/sky")));

        let shader = ShaderDescriptor {
            id: "shader/effect".to_owned(),
            path: "effect.wgsl".to_owned(),
            source: "fn effect() {}".to_owned(),
            keywords: Vec::new(),
        };
        assert!(projector.hold_defined_shader(&shader));
        assert!(!projector.hold_defined_shader(&shader));
        assert!(projector.reconcile().expect("held").ops.is_empty());
        projector.resources_mut().shaders.remove("shader/effect");
        assert_eq!(
            projector.reconcile().expect("released").ops,
            [RenderDiff::ReleaseShader {
                id: "shader/effect".to_owned()
            }]
        );
    }

    fn material() -> RenderMaterialDescriptor {
        RenderMaterialDescriptor {
            color: [0.4, 0.5, 0.6, 1.0],
            alpha_mode: Default::default(),
            ..RenderMaterialDescriptor::plain("material/plain")
        }
    }

    fn mesh() -> StaticMeshAsset {
        StaticMeshAsset {
            asset: "mesh/triangle".to_string(),
            payload: MeshPayloadDescriptor {
                texture_space: None,
                distance_field: None,
                layout: MeshBufferLayout {
                    vertex_count: 3,
                    index_count: 3,
                    index_width: MeshIndexWidth::U32,
                    attributes: vec![
                        MeshAttribute {
                            name: MeshAttributeName::Position,
                            components: 3,
                            kind: MeshAttributeKind::F32,
                        },
                        MeshAttribute {
                            name: MeshAttributeName::Normal,
                            components: 3,
                            kind: MeshAttributeKind::F32,
                        },
                    ],
                },
                groups: vec![MeshGroupDescriptor {
                    material_slot: 0,
                    start: 0,
                    count: 3,
                }],
                bounds: MeshBoundsDescriptor {
                    min: [0.0; 3],
                    max: [1.0, 1.0, 0.0],
                },
                source: MeshPayloadSource::Inline {
                    positions: vec![0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0].into(),
                    normals: vec![0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0].into(),
                    uvs: None,
                    colors: None,
                    indices: vec![0, 1, 2].into(),
                },
                provenance: MeshProvenance::StaticAsset,
                layer_weights: None,
                layer_palette: Vec::new(),
                billboard: false,
                vertex_occlusion: false,
                morph: None,
                product_data: None,
                water_bed: None,
                closed_solid: None,
            },
            material_slots: vec![MeshMaterialSlot {
                slot: 0,
                material: "material/plain".to_string(),
            }],
            collision: MeshCollisionPolicy::VisualOnly,
            deferred: false,
        }
    }

    fn animated_mesh() -> AnimatedMeshAsset {
        AnimatedMeshAsset {
            asset: "mesh-animation/character".to_string(),
            runtime_format: AnimatedMeshRuntimeFormat::Glb,
            identity: Some("first".to_string()),
            clips: vec![AnimationClipDescriptor {
                id: "idle".to_string(),
                name: Some("Idle".to_string()),
                duration_seconds: Some(1.0),
            }],
            rig: Some(AnimationRigSignature {
                joints: vec![
                    AnimationRigJoint {
                        id: "Root".to_owned(),
                        parent: None,
                    },
                    AnimationRigJoint {
                        id: "Hand".to_owned(),
                        parent: Some("Root".to_owned()),
                    },
                ],
                bind_rest: Vec::new(),
            }),
            clip_packs: vec![],
            default_clip: Some("idle".to_string()),
            embedded_material_slots: vec![],
            material_slots: vec![MeshMaterialSlot {
                slot: 0,
                material: "material/plain".to_string(),
            }],
            bounds: MeshBoundsDescriptor {
                min: [-0.5, 0.0, -0.5],
                max: [0.5, 2.0, 0.5],
            },
            deferred: false,
            splat_color_sets: 0,
        }
    }

    fn primitive(geometry: Geometry) -> Appearance {
        Appearance::Primitive {
            geometry,
            material: Material::DEFAULT,
        }
    }

    /// A projector whose catalog resources are already defined.
    fn projector() -> RuntimeAppearanceProjector {
        let mut projector = RuntimeAppearanceProjector::new(RuntimeAppearanceCatalog {
            resources: AppearanceResources {
                materials: vec![material()].into(),
                static_meshes: vec![Arc::new(mesh())].into(),
                animated_meshes: vec![Arc::new(animated_mesh())].into(),
                ..AppearanceResources::default()
            },
            appearances: [
                (CUBE.to_owned(), primitive(Geometry::Cube)),
                (SPHERE.to_owned(), primitive(Geometry::Sphere)),
                (
                    MESH.to_owned(),
                    Appearance::StaticMesh {
                        asset: "mesh/triangle".to_owned(),
                        material_overrides: Vec::new(),
                        material_parameters: Default::default(),
                        deformed: None,
                    },
                ),
                (
                    BODY.to_owned(),
                    Appearance::AnimatedMesh {
                        splat: Default::default(),
                        inspection: Default::default(),
                        asset: "mesh-animation/character".to_owned(),
                        material_overrides: Vec::new(),
                        material_parameters: BTreeMap::new(),
                    },
                ),
            ]
            .into_iter()
            .map(|(id, appearance)| (id, Arc::new(appearance)))
            .collect(),
        });
        assert_eq!(
            kinds(&projector.reconcile().unwrap()),
            ["define-material", "define-mesh", "define-animated"]
        );
        projector
    }

    fn fact(id: u64) -> RuntimeAppearanceFact<'static> {
        RuntimeAppearanceFact {
            object_id: id,
            parent_object_id: None,
            appearance: CUBE,
            transform: Transform::IDENTITY,
            visible: true,
            layer: RenderLayer::Scene,
            joint: None,
            shadow_casting: Default::default(),
        }
    }

    fn child(id: u64, parent: u64) -> RuntimeAppearanceFact<'static> {
        RuntimeAppearanceFact {
            parent_object_id: Some(parent),
            ..fact(id)
        }
    }

    fn moved(id: u64, x: f32) -> RuntimeAppearanceFact<'static> {
        let mut fact = fact(id);
        fact.transform.translation = [x, 0.0, 0.0];
        fact
    }

    fn ambient_light(id: u64, parent_object_id: Option<u64>) -> RuntimeLightFact {
        RuntimeLightFact {
            light_id: id,
            parent_object_id,
            light: LightDescriptor::Ambient {
                color: [0.2, 0.3, 0.4],
                intensity: 0.5,
                enabled: true,
                shadow_intent: LightShadowIntent::Requested,
                shadow: Default::default(),
                range: None,
            },
        }
    }

    fn kinds(frame: &RenderFrameDiff) -> Vec<&'static str> {
        frame
            .ops
            .iter()
            .map(|operation| match operation {
                RenderDiff::Create { .. } => "create",
                RenderDiff::CreateStaticMeshInstance { .. } => "create-mesh",
                RenderDiff::CreateAnimatedMeshInstance { .. } => "create-animated",
                RenderDiff::CreateLight { .. } => "create-light",
                RenderDiff::Destroy { .. } => "destroy",
                RenderDiff::Update { .. } => "update",
                RenderDiff::UpdateLight { .. } => "update-light",
                RenderDiff::SetParentJoint { .. } => "joint",
                RenderDiff::SetAnimatedMeshInspection { .. } => "inspection",
                RenderDiff::SetMaterialInstanceParameters {
                    parameters: Some(_),
                    ..
                } => "parameters",
                RenderDiff::SetMaterialInstanceParameters { .. } => "clear-parameters",
                RenderDiff::DefineMaterial { .. } => "define-material",
                RenderDiff::DefineStaticMesh { .. } => "define-mesh",
                RenderDiff::DefineAnimatedMesh { .. } => "define-animated",
                RenderDiff::ReleaseStaticMesh { .. } => "release-mesh",
                RenderDiff::ReplaceMeshPayload { .. } => "payload",
                _ => "other",
            })
            .collect()
    }

    #[test]
    fn a_batch_touches_only_the_objects_it_changes() {
        let mut projector = projector();
        let everything: Vec<_> = (1..=1_000).map(fact).collect();
        let created = projector.project(&everything).unwrap();
        assert_eq!(
            created
                .ops
                .iter()
                .filter(|op| matches!(op, RenderDiff::Create { .. }))
                .count(),
            1_000
        );
        let handle = projector.object_handle(7).unwrap();

        let frame = projector.apply(&[moved(7, 3.0)], &[]).unwrap();
        assert!(matches!(
            frame.ops.as_slice(),
            [RenderDiff::Update { handle: updated, transform: Some(_), material: None, visible: None, metadata: None }]
                if *updated == handle
        ));
        assert!(projector.apply(&[moved(7, 3.0)], &[]).unwrap().is_empty());

        let hidden = RuntimeAppearanceFact {
            visible: false,
            ..moved(7, 3.0)
        };
        assert!(matches!(
            projector.apply(&[hidden], &[]).unwrap().ops.as_slice(),
            [RenderDiff::Update {
                visible: Some(false),
                transform: None,
                ..
            }]
        ));

        let removed = projector.apply(&[], &[7, 99_999]).unwrap();
        assert!(
            matches!(removed.ops.as_slice(), [RenderDiff::Destroy { handle: destroyed }] if *destroyed == handle)
        );
        assert_eq!(projector.retained_objects(), 999);
    }

    #[test]
    fn a_snapshot_is_the_complete_object_set() {
        let mut projector = projector();
        projector.project(&[fact(1), fact(2), fact(3)]).unwrap();
        let frame = projector
            .project(&[fact(1), moved(3, 2.0), fact(4)])
            .unwrap();
        assert_eq!(kinds(&frame), ["destroy", "update", "create"]);
        assert!(projector.object_handle(2).is_none());
        assert!(projector
            .project(&[fact(1), moved(3, 2.0), fact(4)])
            .unwrap()
            .is_empty());
    }

    #[test]
    fn parents_create_first_and_a_recreated_parent_recreates_its_subtree() {
        let mut projector = projector();
        let initial = projector
            .apply(&[child(3, 2), child(2, 1), fact(1)], &[])
            .unwrap();
        assert_eq!(kinds(&initial), ["create", "create", "create"]);
        let RenderDiff::Create { parent: None, .. } = &initial.ops[0] else {
            panic!("the root is created first");
        };
        projector
            .apply_lights(&[ambient_light(1, Some(2))], &[])
            .unwrap();

        // A geometry change recreates the object, its descendants and their lights.
        let sphere = RuntimeAppearanceFact {
            appearance: SPHERE,
            ..child(2, 1)
        };
        let frame = projector.apply(&[sphere], &[]).unwrap();
        assert_eq!(
            kinds(&frame),
            [
                "destroy",
                "destroy",
                "destroy",
                "create",
                "create",
                "create-light"
            ]
        );

        // Reparenting recreates only the moved branch.
        let frame = projector.apply(&[fact(3)], &[]).unwrap();
        assert_eq!(kinds(&frame), ["destroy", "create"]);
        let RenderDiff::Create { parent: None, .. } = &frame.ops[1] else {
            panic!("object 3 moved to the root");
        };
    }

    #[test]
    fn removing_a_parent_needs_its_children_removed_or_moved() {
        let mut projector = projector();
        projector.apply(&[fact(1), child(2, 1)], &[]).unwrap();
        projector
            .apply_lights(&[ambient_light(5, Some(1))], &[])
            .unwrap();
        assert_eq!(
            projector.apply(&[], &[1]),
            Err(AppearanceProjectionError::MissingParent { id: 2, parent: 1 })
        );
        assert_eq!(
            projector.apply(&[fact(2)], &[1]),
            Err(AppearanceProjectionError::MissingLightParent { id: 5, parent: 1 })
        );
        projector.apply_lights(&[], &[5]).unwrap();
        let frame = projector.apply(&[fact(2)], &[1]).unwrap();
        assert_eq!(kinds(&frame), ["destroy", "destroy", "create"]);
        assert_eq!(projector.retained_objects(), 1);
    }

    #[test]
    fn one_batch_creates_a_parent_with_its_light_and_removes_them_together() {
        let mut projector = projector();
        let frame = projector
            .change_with_lights(&[fact(1)], None, &[ambient_light(5, Some(1))], &[])
            .unwrap();
        assert_eq!(kinds(&frame), ["create", "create-light"]);
        assert_eq!(projector.retained_lights(), 1);
        // The complete object set omits the parent; its light leaves with it.
        let frame = projector.change_with_lights(&[], None, &[], &[5]).unwrap();
        assert_eq!(projector.retained_objects(), 0);
        assert_eq!(projector.retained_lights(), 0);
        assert!(!frame.ops.is_empty());
    }

    #[test]
    fn a_refused_batch_changes_nothing() {
        let mut projector = projector();
        projector.apply(&[fact(1), fact(2)], &[]).unwrap();
        let handle = projector.object_handle(1).unwrap();

        assert!(matches!(
            projector.apply(&[moved(1, 5.0), child(2, 99)], &[]),
            Err(AppearanceProjectionError::MissingParent { id: 2, parent: 99 })
        ));
        assert!(matches!(
            projector.apply(&[child(1, 2), child(2, 1)], &[]),
            Err(AppearanceProjectionError::ParentCycle { .. })
        ));
        assert_eq!(projector.object_handle(1), Some(handle));
        assert!(projector
            .apply(&[fact(1), fact(2)], &[])
            .unwrap()
            .is_empty());

        // A resource, and an object left out, wait for a batch that lands.
        projector
            .resources_mut()
            .textures
            .push(texture("texture/late"));
        let unknown = RuntimeAppearanceFact {
            appearance: "appearance/missing",
            ..fact(3)
        };
        assert!(projector.apply(&[unknown, child(2, 99)], &[]).is_err());
        assert!(projector.take_missing_references().is_empty());
        let frame = projector.apply(&[unknown], &[]).unwrap();
        assert!(matches!(
            frame.ops.as_slice(),
            [RenderDiff::DefineTexture { texture }] if texture.id == "texture/late"
        ));
        assert_eq!(projector.take_missing_references().len(), 1);
    }

    #[test]
    fn an_unknown_appearance_is_noted_and_the_batch_goes_on() {
        let mut projector = projector();
        projector.apply(&[fact(1), fact(2)], &[]).unwrap();
        let unknown = RuntimeAppearanceFact {
            appearance: "appearance/missing",
            ..moved(2, 1.0)
        };
        let frame = projector
            .apply(&[moved(1, 5.0), unknown, moved(3, 1.0)], &[])
            .unwrap();
        assert_eq!(kinds(&frame), ["update", "create"]);
        assert_eq!(projector.object_appearance(2), fact(2).appearance.into());
        assert_eq!(
            projector.take_missing_references(),
            [MissingReference::Appearance {
                object: 2,
                appearance: "appearance/missing".to_owned(),
            }]
        );
    }

    /// A product republishing a fact that names an unknown appearance is
    /// told once, until the object names a known one or goes; a removal
    /// named with such a fact still removes the object.
    #[test]
    fn an_unknown_appearance_is_noted_once_and_a_removal_named_with_it_goes_ahead() {
        let mut projector = projector();
        projector.apply(&[fact(1), fact(2)], &[]).unwrap();
        let unknown = |id| RuntimeAppearanceFact {
            appearance: "appearance/missing",
            ..fact(id)
        };
        // Retained 1 keeps what it showed and new 3 is left out, each noted.
        assert!(projector
            .project(&[unknown(1), fact(2), unknown(3)])
            .unwrap()
            .is_empty());
        assert_eq!(projector.take_missing_references().len(), 2);
        assert!(projector
            .project(&[unknown(1), fact(2), unknown(3)])
            .unwrap()
            .is_empty());
        assert!(projector.take_missing_references().is_empty());
        // A known fact ends the note; naming the unknown again notes again.
        projector.apply(&[fact(1)], &[]).unwrap();
        projector.apply(&[unknown(1)], &[]).unwrap();
        assert_eq!(projector.take_missing_references().len(), 1);
        // A complete set omitting the left-out 3 forgets it.
        projector.project(&[unknown(1), fact(2)]).unwrap();
        projector.apply(&[unknown(3)], &[]).unwrap();
        assert_eq!(projector.take_missing_references().len(), 1);
        // The removal goes ahead, unnoted.
        let frame = projector.apply(&[unknown(2)], &[2]).unwrap();
        assert_eq!(kinds(&frame), ["destroy"]);
        assert!(projector.take_missing_references().is_empty());
        assert_eq!(projector.object_appearance(2), None);
    }

    /// A new object left out takes what it parents in the same change with
    /// it, under its one note, instead of refusing the change.
    #[test]
    fn a_left_out_parent_takes_its_children_and_lights_with_it() {
        let mut projector = projector();
        let unknown = RuntimeAppearanceFact {
            appearance: "appearance/missing",
            ..fact(1)
        };
        let child = RuntimeAppearanceFact {
            parent_object_id: Some(1),
            ..fact(2)
        };
        let grandchild = RuntimeAppearanceFact {
            parent_object_id: Some(2),
            ..fact(3)
        };
        let light = ambient_light(7, Some(2));
        let frame = projector
            .change_with_lights(
                &[unknown, child, grandchild, fact(4)],
                Some(&[]),
                std::slice::from_ref(&light),
                &[],
            )
            .unwrap();
        assert_eq!(kinds(&frame), ["create"]);
        assert_eq!(projector.retained_lights(), 0);
        assert_eq!(
            projector.take_missing_references(),
            [MissingReference::Appearance {
                object: 1,
                appearance: "appearance/missing".to_owned(),
            }]
        );
        // Named with a known appearance, the parent brings them in.
        projector
            .change_with_lights(&[fact(1), child, grandchild], Some(&[]), &[light], &[])
            .unwrap();
        assert_eq!(projector.retained_objects(), 4);
        assert_eq!(projector.retained_lights(), 1);
        assert!(projector.take_missing_references().is_empty());
    }

    /// An appearance whose values change at every update notes what it
    /// misses once, until that changes.
    #[test]
    fn a_missing_resource_is_noted_once_per_appearance() {
        let mut projector = projector();
        let ghost = |tint: f32| Appearance::StaticMesh {
            asset: "mesh/absent".to_owned(),
            material_overrides: Vec::new(),
            material_parameters: BTreeMap::from([(
                0,
                MaterialInstanceParameters {
                    base_color: None,
                    texture_tint: [tint, 1.0, 1.0, 1.0],
                    emission: None,
                },
            )]),
            deformed: None,
        };
        projector.insert_appearance("appearance/ghost".to_owned(), ghost(1.0));
        let shown = |id| RuntimeAppearanceFact {
            appearance: "appearance/ghost",
            ..fact(id)
        };
        projector.apply(&[shown(1), shown(2)], &[]).unwrap();
        assert_eq!(projector.take_missing_references().len(), 1);
        for step in 0..3 {
            projector.insert_appearance(
                "appearance/ghost".to_owned(),
                ghost(0.5 - step as f32 * 0.1),
            );
            projector.apply(&[shown(1), shown(2)], &[]).unwrap();
            assert!(projector.take_missing_references().is_empty());
        }
        // Defined, then gone again: noted again.
        projector.insert_appearance(
            "appearance/ghost".to_owned(),
            Appearance::StaticMesh {
                asset: "mesh/triangle".to_owned(),
                material_overrides: Vec::new(),
                material_parameters: BTreeMap::new(),
                deformed: None,
            },
        );
        projector.apply(&[shown(1)], &[]).unwrap();
        projector.insert_appearance("appearance/ghost".to_owned(), ghost(1.0));
        projector.apply(&[shown(1)], &[]).unwrap();
        assert_eq!(projector.take_missing_references().len(), 1);
    }

    /// A known fact and then an unknown one for one object, in every change,
    /// note once.
    #[test]
    fn a_known_then_unknown_fact_notes_once() {
        let mut projector = projector();
        projector.apply(&[fact(1)], &[]).unwrap();
        let unknown = RuntimeAppearanceFact {
            appearance: "appearance/missing",
            ..fact(1)
        };
        for _ in 0..3 {
            projector.apply(&[fact(1), unknown], &[]).unwrap();
        }
        assert_eq!(projector.take_missing_references().len(), 1);
    }

    /// An object named twice takes its last fact, even one equal to the
    /// retained object, and a fact keeps an object its removal names.
    #[test]
    fn an_object_named_twice_takes_its_last_fact() {
        let mut projector = projector();
        projector.apply(&[fact(1)], &[]).unwrap();
        let handle = projector.object_handle(1).unwrap();
        assert!(projector
            .apply(&[moved(1, 2.0), fact(1)], &[])
            .unwrap()
            .is_empty());
        let moved_last = projector.apply(&[fact(1), moved(1, 2.0)], &[]).unwrap();
        assert!(matches!(
            moved_last.ops.as_slice(),
            [RenderDiff::Update { handle: updated, transform: Some(transform), .. }]
                if *updated == handle && transform.translation == [2.0, 0.0, 0.0]
        ));
        // Only the last fact's appearance is resolved.
        let unknown = || RuntimeAppearanceFact {
            appearance: "appearance/absent",
            ..fact(1)
        };
        assert!(projector
            .apply(&[unknown(), moved(1, 2.0)], &[])
            .unwrap()
            .is_empty());
        // A last fact naming an unknown appearance leaves the object as it was.
        assert!(projector
            .apply(&[moved(1, 3.0), unknown()], &[])
            .unwrap()
            .is_empty());
        assert_eq!(
            projector.take_missing_references(),
            [MissingReference::Appearance {
                object: 1,
                appearance: "appearance/absent".to_owned(),
            }]
        );
        assert!(projector.apply(&[moved(1, 2.0)], &[1]).unwrap().is_empty());
        assert_eq!(projector.object_handle(1), Some(handle));
        // A last fact that needs a new renderer object takes the place of one
        // that only moved it.
        let relaid = RuntimeAppearanceFact {
            layer: RenderLayer::Debug,
            ..moved(1, 4.0)
        };
        assert_eq!(
            kinds(&projector.apply(&[moved(1, 3.0), relaid], &[]).unwrap()),
            ["destroy", "create"]
        );

        let light = ambient_light(7, None);
        projector
            .apply_lights(std::slice::from_ref(&light), &[])
            .unwrap();
        let mut brighter = light.clone();
        if let LightDescriptor::Ambient { intensity, .. } = &mut brighter.light {
            *intensity = 0.9;
        }
        assert!(projector
            .apply_lights(&[brighter, light.clone()], &[7])
            .unwrap()
            .is_empty());
    }

    #[test]
    fn lights_share_the_retained_scene_with_objects() {
        let mut projector = projector();
        projector.apply(&[fact(7)], &[]).unwrap();
        let object = projector.object_handle(7).unwrap();
        let light = projector
            .apply_lights(&[ambient_light(7, Some(7))], &[])
            .unwrap();
        assert!(matches!(
            light.ops.as_slice(),
            [RenderDiff::CreateLight { parent: Some(parent), .. }] if *parent == object
        ));

        let mut brighter = ambient_light(7, Some(7));
        if let LightDescriptor::Ambient { intensity, .. } = &mut brighter.light {
            *intensity = 1.0;
        }
        assert_eq!(
            kinds(&projector.apply_lights(&[brighter], &[]).unwrap()),
            ["update-light"]
        );
        assert_eq!(
            kinds(&projector.apply(&[moved(7, 1.0)], &[]).unwrap()),
            ["update"]
        );
        assert_eq!(
            kinds(&projector.apply_lights(&[], &[7]).unwrap()),
            ["destroy"]
        );
        assert_eq!(projector.retained_lights(), 0);
    }

    #[test]
    fn a_changed_appearance_reaches_the_objects_showing_it() {
        let mut projector = projector();
        let mesh = RuntimeAppearanceFact {
            appearance: MESH,
            ..fact(2)
        };
        projector.apply(&[fact(1), mesh, fact(3)], &[]).unwrap();
        let cube = projector.object_handle(1).unwrap();

        if let Some(Appearance::Primitive { material, .. }) = projector.appearance_mut(CUBE) {
            material.color = [1.0, 0.0, 0.0, 1.0];
        }
        let frame = projector.reconcile().unwrap();
        assert_eq!(kinds(&frame), ["update", "update"]);
        assert!(
            matches!(&frame.ops[0], RenderDiff::Update { handle, material: Some(_), .. } if *handle == cube)
        );

        // Material overrides are fixed at creation.
        if let Some(Appearance::StaticMesh {
            material_overrides, ..
        }) = projector.appearance_mut(MESH)
        {
            material_overrides.push(MeshMaterialSlot {
                slot: 0,
                material: "material/plain".to_owned(),
            });
        }
        assert_eq!(
            kinds(&projector.reconcile().unwrap()),
            ["destroy", "create-mesh"]
        );
        assert_eq!(projector.appearance_users(MESH), 1);
        projector.apply(&[], &[2]).unwrap();
        assert_eq!(projector.appearance_users(MESH), 0);
    }

    #[test]
    fn a_deformed_mesh_replaces_its_instances_payload_only_when_it_changes() {
        let mut projector = projector();
        let mesh = RuntimeAppearanceFact {
            appearance: MESH,
            ..fact(2)
        };
        projector.apply(&[mesh], &[]).unwrap();
        let handle = projector.object_handle(2);
        let shape = Arc::new(projector.resources().static_meshes[0].payload.clone());
        let deform = |projector: &mut RuntimeAppearanceProjector, next: Option<&Arc<_>>| {
            if let Some(Appearance::StaticMesh { deformed, .. }) = projector.appearance_mut(MESH) {
                *deformed = next.cloned();
            }
        };
        deform(&mut projector, Some(&shape));
        assert_eq!(kinds(&projector.reconcile().unwrap()), ["payload"]);
        // The same shape is not sent again.
        deform(&mut projector, Some(&shape));
        assert!(projector.reconcile().unwrap().ops.is_empty());
        let mut moved = (*shape).clone();
        moved.bounds.max[1] = 3.0;
        deform(&mut projector, Some(&Arc::new(moved)));
        assert_eq!(kinds(&projector.reconcile().unwrap()), ["payload"]);
        assert_eq!(projector.object_handle(2), handle);
        // An object shown later starts in the current shape.
        let shown = projector
            .apply(
                &[RuntimeAppearanceFact {
                    appearance: MESH,
                    ..fact(3)
                }],
                &[],
            )
            .unwrap();
        assert_eq!(kinds(&shown), ["create-mesh", "payload"]);
        // Dropping the shape draws the asset again, as a new instance.
        deform(&mut projector, None);
        assert_eq!(
            kinds(&projector.reconcile().unwrap()),
            ["destroy", "destroy", "create-mesh", "create-mesh"]
        );
    }

    #[test]
    fn a_redefined_mesh_destroys_its_instances_before_redefining_them() {
        let mut projector = projector();
        let mesh = |id| RuntimeAppearanceFact {
            appearance: MESH,
            ..fact(id)
        };
        projector
            .apply(&[mesh(1), child(2, 1), mesh(4)], &[])
            .unwrap();
        projector
            .apply_lights(&[ambient_light(3, Some(1))], &[])
            .unwrap();

        let mesh = projector.resources().static_meshes[0].asset.clone();
        Arc::make_mut(
            projector
                .resources_mut()
                .static_meshes
                .get_mut(&mesh)
                .expect("the mesh"),
        )
        .payload
        .bounds
        .max[0] = 2.0;
        let frame = projector.reconcile().unwrap();
        assert_eq!(
            kinds(&frame),
            [
                "destroy",
                "destroy",
                "destroy",
                "destroy",
                "define-mesh",
                "create-mesh",
                "create-mesh",
                "create",
                "create-light"
            ]
        );
    }

    #[test]
    fn inspection_updates_in_place_and_a_released_mesh_is_released_once() {
        let mut projector = projector();
        let body = RuntimeAppearanceFact {
            appearance: BODY,
            ..fact(1)
        };
        projector.apply(&[body], &[]).unwrap();
        let handle = projector.object_handle(1);
        if let Some(Appearance::AnimatedMesh { inspection, .. }) = projector.appearance_mut(BODY) {
            inspection.wireframe = true;
        }
        assert_eq!(kinds(&projector.reconcile().unwrap()), ["inspection"]);
        assert_eq!(projector.object_handle(1), handle);

        projector
            .resources_mut()
            .static_meshes
            .remove("mesh/triangle");
        assert_eq!(kinds(&projector.reconcile().unwrap()), ["release-mesh"]);
        assert!(projector.reconcile().unwrap().is_empty());
    }

    #[test]
    fn material_parameters_follow_creation_and_update_in_place() {
        let parameters = |red: f32| render_model::MaterialInstanceParameters {
            base_color: Some([red, 0.0, 0.0, 1.0]),
            texture_tint: [1.0; 4],
            emission: None,
        };
        let mut projector = projector();
        if let Some(Appearance::AnimatedMesh {
            material_parameters,
            ..
        }) = projector.appearance_mut(BODY)
        {
            material_parameters.insert(0, parameters(1.0));
        }
        let body = RuntimeAppearanceFact {
            appearance: BODY,
            ..fact(1)
        };
        // A new instance takes the appearance's parameters after it exists.
        let frame = projector.apply(&[body], &[]).unwrap();
        assert_eq!(kinds(&frame), ["create-animated", "parameters"]);
        let handle = projector.object_handle(1);

        let set = |projector: &mut RuntimeAppearanceProjector, value| {
            if let Some(Appearance::AnimatedMesh {
                material_parameters,
                ..
            }) = projector.appearance_mut(BODY)
            {
                *material_parameters = value;
            }
        };
        set(&mut projector, BTreeMap::from([(0, parameters(0.5))]));
        assert_eq!(kinds(&projector.reconcile().unwrap()), ["parameters"]);
        set(&mut projector, BTreeMap::new());
        assert_eq!(kinds(&projector.reconcile().unwrap()), ["clear-parameters"]);
        assert_eq!(projector.object_handle(1), handle, "updated in place");
    }

    #[test]
    fn joint_attachments_follow_the_child_fact() {
        let mut projector = projector();
        let body = RuntimeAppearanceFact {
            appearance: BODY,
            ..fact(1)
        };
        let sword = |joint| RuntimeAppearanceFact {
            joint,
            ..child(2, 1)
        };
        // A joint the body does not have is kept and noted: the sword hangs
        // at the body's origin.
        let frame = projector.apply(&[body, sword(Some("Tail"))], &[]).unwrap();
        assert_eq!(kinds(&frame), ["create-animated", "create", "joint"]);
        assert_eq!(
            projector.take_missing_references(),
            [MissingReference::Joint {
                object: 2,
                joint: "Tail".to_owned(),
                problem: JointAttachmentProblem::MissingJoint,
            }]
        );
        projector.apply(&[sword(Some("Hand"))], &[]).unwrap();
        assert!(projector.take_missing_references().is_empty());

        let moved_sword = RuntimeAppearanceFact {
            transform: Transform {
                translation: [0.0, 1.0, 0.0],
                ..Transform::IDENTITY
            },
            ..sword(Some("Hand"))
        };
        assert_eq!(
            kinds(&projector.apply(&[moved_sword], &[]).unwrap()),
            ["update"]
        );
        assert!(matches!(
            projector.apply(&[sword(None)], &[]).unwrap().ops.as_slice(),
            [
                RenderDiff::Update { .. },
                RenderDiff::SetParentJoint { joint: None, .. }
            ]
        ));
        projector.apply(&[sword(Some("Hand"))], &[]).unwrap();

        // The body changes to an appearance without the joint, and the
        // sword that stays put is noted.
        let cube_body = RuntimeAppearanceFact {
            appearance: CUBE,
            ..fact(1)
        };
        projector.apply(&[cube_body], &[]).unwrap();
        assert!(matches!(
            projector.take_missing_references().as_slice(),
            [MissingReference::Joint {
                object: 2,
                problem: JointAttachmentProblem::ParentNotAnimated,
                ..
            }]
        ));
        projector
            .apply(
                &[
                    fact(3),
                    RuntimeAppearanceFact {
                        joint: Some("Hand"),
                        ..child(4, 3)
                    },
                ],
                &[],
            )
            .unwrap();
        assert!(matches!(
            projector.take_missing_references().as_slice(),
            [MissingReference::Joint {
                object: 4,
                problem: JointAttachmentProblem::ParentNotAnimated,
                ..
            }]
        ));
    }

    /// A renderer that keeps only what a product can observe, and refuses any
    /// operation on a handle it does not hold.
    #[derive(Default)]
    struct Renderer {
        nodes: BTreeMap<RenderHandle, Realized>,
    }

    #[derive(Clone, Debug, PartialEq)]
    struct Realized {
        parent: Option<RenderHandle>,
        object: u64,
        shape: String,
        material: Option<Material>,
        transform: Transform,
        visible: bool,
        joint: Option<String>,
    }

    impl Renderer {
        fn apply(&mut self, frame: &RenderFrameDiff) {
            for operation in &frame.ops {
                match operation {
                    RenderDiff::Create {
                        handle,
                        parent,
                        node,
                    } => self.create(
                        *handle,
                        *parent,
                        &node.metadata,
                        format!("{:?}", node.geometry),
                        Some(node.material),
                        node.transform,
                        node.visible,
                    ),
                    RenderDiff::CreateStaticMeshInstance {
                        handle,
                        parent,
                        instance,
                    } => self.create(
                        *handle,
                        *parent,
                        &instance.metadata,
                        format!("{} {:?}", instance.asset, instance.material_overrides),
                        None,
                        instance.transform,
                        instance.visible,
                    ),
                    RenderDiff::Destroy { handle } => {
                        assert!(
                            self.nodes.contains_key(handle),
                            "destroy of stale {handle:?}"
                        );
                        let mut doomed = vec![*handle];
                        while let Some(next) = doomed.pop() {
                            self.nodes.remove(&next);
                            doomed.extend(
                                self.nodes
                                    .iter()
                                    .filter(|(_, node)| node.parent == Some(next))
                                    .map(|(child, _)| *child),
                            );
                        }
                    }
                    RenderDiff::Update {
                        handle,
                        transform,
                        material,
                        visible,
                        metadata,
                    } => {
                        let node = self.nodes.get_mut(handle).expect("update of a live handle");
                        node.transform = transform.unwrap_or(node.transform);
                        node.material = material.or(node.material);
                        node.visible = visible.unwrap_or(node.visible);
                        if let Some(metadata) = metadata {
                            node.object = metadata.source_entity.unwrap();
                        }
                    }
                    RenderDiff::SetParentJoint { handle, joint } => {
                        self.nodes
                            .get_mut(handle)
                            .expect("joint of a live handle")
                            .joint = joint.clone();
                    }
                    RenderDiff::DefineMaterial { .. }
                    | RenderDiff::DefineStaticMesh { .. }
                    | RenderDiff::DefineAnimatedMesh { .. } => {}
                    other => panic!("unexpected operation {other:?}"),
                }
            }
        }

        #[allow(clippy::too_many_arguments)]
        fn create(
            &mut self,
            handle: RenderHandle,
            parent: Option<RenderHandle>,
            metadata: &RenderMetadata,
            shape: String,
            material: Option<Material>,
            transform: Transform,
            visible: bool,
        ) {
            assert!(
                !self.nodes.contains_key(&handle),
                "{handle:?} created twice"
            );
            if let Some(parent) = parent {
                assert!(
                    self.nodes.contains_key(&parent),
                    "parent {parent:?} is not live"
                );
            }
            self.nodes.insert(
                handle,
                Realized {
                    parent,
                    object: metadata.source_entity.unwrap(),
                    shape,
                    material,
                    transform,
                    visible,
                    joint: None,
                },
            );
        }

        /// The realized scene by product object identity.
        fn by_object(&self) -> BTreeMap<u64, (Option<u64>, Realized)> {
            self.nodes
                .values()
                .map(|node| {
                    let parent = node.parent.map(|parent| self.nodes[&parent].object);
                    let mut node = node.clone();
                    node.parent = None;
                    (node.object, (parent, node))
                })
                .collect()
        }
    }

    struct Rng(u64);

    impl Rng {
        fn below(&mut self, bound: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % bound
        }
    }

    #[derive(Clone, Copy)]
    struct Product {
        parent: Option<u64>,
        appearance: &'static str,
        x: f32,
        visible: bool,
    }

    #[test]
    fn incremental_batches_realize_the_same_scene_as_one_snapshot() {
        const OBJECTS: u64 = 40;
        const APPEARANCES: [&str; 3] = [CUBE, SPHERE, MESH];
        let mut rng = Rng(0x8737_5eed);
        let mut projector = projector();
        let mut renderer = Renderer::default();
        let mut products: BTreeMap<u64, Product> = BTreeMap::new();
        let mut red = false;
        for batch in 1..=300 {
            // Change a few objects. A parent always has a smaller identity,
            // so no batch can make a cycle; a removal takes its subtree.
            let mut next = products.clone();
            for _ in 0..=rng.below(5) {
                let id = 1 + rng.below(OBJECTS);
                let parent = (rng.below(2) == 0 && id > 1)
                    .then(|| 1 + rng.below(id - 1))
                    .filter(|parent| next.contains_key(parent));
                match (next.get(&id).copied(), rng.below(6)) {
                    (None, _) => {
                        next.insert(
                            id,
                            Product {
                                parent,
                                appearance: APPEARANCES[rng.below(3) as usize],
                                x: rng.below(100) as f32,
                                visible: true,
                            },
                        );
                    }
                    (Some(mut product), 0) => {
                        product.parent = parent;
                        next.insert(id, product);
                    }
                    (Some(mut product), 1) => {
                        product.appearance = APPEARANCES[rng.below(3) as usize];
                        next.insert(id, product);
                    }
                    (Some(mut product), 2) => {
                        product.visible = !product.visible;
                        next.insert(id, product);
                    }
                    (Some(_), 3) => {
                        let mut doomed = vec![id];
                        while let Some(gone) = doomed.pop() {
                            next.remove(&gone);
                            doomed.extend(
                                next.iter()
                                    .filter(|(_, product)| product.parent == Some(gone))
                                    .map(|(child, _)| *child),
                            );
                        }
                    }
                    (Some(mut product), _) => {
                        product.x += 1.0;
                        next.insert(id, product);
                    }
                }
            }
            let facts: Vec<_> = next
                .iter()
                .filter(|(id, product)| {
                    products.get(id).is_none_or(|old| {
                        old.parent != product.parent
                            || old.appearance != product.appearance
                            || old.x != product.x
                            || old.visible != product.visible
                    })
                })
                .map(|(id, product)| RuntimeAppearanceFact {
                    object_id: *id,
                    parent_object_id: product.parent,
                    appearance: product.appearance,
                    transform: Transform {
                        translation: [product.x, 0.0, 0.0],
                        ..Transform::IDENTITY
                    },
                    visible: product.visible,
                    layer: RenderLayer::Scene,
                    joint: None,
                    shadow_casting: Default::default(),
                })
                .collect();
            let removals: Vec<u64> = products
                .keys()
                .filter(|id| !next.contains_key(id))
                .copied()
                .collect();
            renderer.apply(&projector.apply(&facts, &removals).unwrap());
            products = next;
            if batch % 20 == 0 {
                red = !red;
                if let Some(Appearance::Primitive { material, .. }) = projector.appearance_mut(CUBE)
                {
                    material.color = if red {
                        [1.0, 0.0, 0.0, 1.0]
                    } else {
                        Material::DEFAULT.color
                    };
                }
                renderer.apply(&projector.reconcile().unwrap());
            }

            if batch % 25 == 0 {
                let mut fresh = RuntimeAppearanceProjector::new(projector.catalog.clone());
                let mut expected = Renderer::default();
                expected.apply(&fresh.reconcile().unwrap());
                let snapshot: Vec<_> = products
                    .iter()
                    .map(|(id, product)| RuntimeAppearanceFact {
                        object_id: *id,
                        parent_object_id: product.parent,
                        appearance: product.appearance,
                        transform: Transform {
                            translation: [product.x, 0.0, 0.0],
                            ..Transform::IDENTITY
                        },
                        visible: product.visible,
                        layer: RenderLayer::Scene,
                        joint: None,
                        shadow_casting: Default::default(),
                    })
                    .collect();
                expected.apply(&fresh.project(&snapshot).unwrap());
                assert_eq!(renderer.by_object(), expected.by_object(), "batch {batch}");
                assert_eq!(renderer.nodes.len(), products.len());
            }
        }
    }
}
