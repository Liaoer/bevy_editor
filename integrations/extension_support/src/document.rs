//! Owned views of unsaved scene data. Keep writes on the editor's operators.
use bevy::{prelude::*, reflect::TypeRegistry};
use jackdaw_bsn::{BsnValue, SceneBsnAst};
pub use jackdaw_extension::document::{SceneDocument, SceneFilePath, SceneOpened};

#[derive(Clone, Debug, PartialEq)]
pub enum AuthoredValue {
    Int(i128),
    Float(f64),
    Bool(bool),
    String(String),
    Type(String),
    Struct(Named),
    TupleStruct(Positional),
    List(Vec<Self>),
    Map(Entries),
}
#[derive(Clone, Debug)]
pub struct Entries(pub Vec<(AuthoredValue, AuthoredValue)>);

// A different serialization order must not invalidate an active preview.
impl PartialEq for Entries {
    fn eq(&self, other: &Self) -> bool {
        self.0.len() == other.0.len() && self.0.iter().all(|entry| other.0.contains(entry))
    }
}
impl PartialEq for Named {
    fn eq(&self, other: &Self) -> bool {
        self.type_path == other.type_path
            && self.fields.len() == other.fields.len()
            && self.fields.iter().all(|field| {
                other
                    .fields
                    .iter()
                    .find(|f| f.name == field.name)
                    .is_some_and(|f| f.value == field.value)
            })
    }
}
#[derive(Clone, Debug)]
pub struct Named {
    pub type_path: String,
    pub fields: Vec<Field>,
}
#[derive(Clone, Debug)]
pub struct Field {
    pub name: String,
    pub value: AuthoredValue,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Positional {
    pub type_path: String,
    pub values: Vec<AuthoredValue>,
}

fn owned(value: BsnValue) -> AuthoredValue {
    use AuthoredValue as V;
    match value {
        BsnValue::Int(x) => V::Int(x),
        BsnValue::Float(x) => V::Float(x),
        BsnValue::Bool(x) => V::Bool(x),
        BsnValue::String(x) => V::String(x),
        BsnValue::Type(x) => V::Type(x),
        BsnValue::Struct(s) => V::Struct(Named {
            type_path: s.type_path,
            fields: s
                .fields
                .0
                .into_iter()
                .map(|f| Field {
                    name: f.name,
                    value: owned(f.value),
                })
                .collect(),
        }),
        BsnValue::TupleStruct(t) => V::TupleStruct(Positional {
            type_path: t.type_path,
            values: t.values.into_iter().map(owned).collect(),
        }),
        BsnValue::List(v) => V::List(v.into_iter().map(owned).collect()),
        BsnValue::Map(m) => V::Map(Entries(
            m.into_iter().map(|(k, v)| (owned(k), owned(v))).collect(),
        )),
    }
}

impl AuthoredValue {
    pub fn field(&self, name: &str) -> Option<&Self> {
        let Self::Struct(s) = self else { return None };
        s.fields.iter().find(|f| f.name == name).map(|f| &f.value)
    }
}

fn component(ast: &SceneBsnAst, entity: Entity, name: &str) -> Option<BsnValue> {
    jackdaw_bsn::get_bsn_field(ast, ast.ast_for(entity)?, name, "")
}

/// Read after queued operator calls have updated the document.
pub fn snapshot(world: &World, entity: Entity, name: &str) -> Option<AuthoredValue> {
    component(world.get_resource::<SceneBsnAst>()?, entity, name).map(owned)
}

#[derive(bevy::ecs::system::SystemParam)]
pub struct AuthoredComponents<'w> {
    ast: Option<Res<'w, SceneBsnAst>>,
}
impl AuthoredComponents<'_> {
    /// Compare the current scene with an earlier validation input.
    pub fn differs_from(&self, baseline: &str) -> bool {
        self.ast
            .as_ref()
            .is_none_or(|ast| ast.is_changed() && jackdaw_bsn::emit_scene(ast) != baseline)
    }
    pub fn snapshot(&self, entity: Entity, name: &str) -> Option<AuthoredValue> {
        component(self.ast.as_ref()?, entity, name).map(owned)
    }
    /// Both results describe the same revision of a component.
    pub fn snapshot_with_text(
        &self,
        entity: Entity,
        name: &str,
    ) -> Option<(AuthoredValue, String)> {
        let raw = component(self.ast.as_ref()?, entity, name)?;
        let text = jackdaw_bsn::emit_value_text(&raw);
        Some((owned(raw), text))
    }
    /// Decode the whole component or a tuple field, without resolving asset handles.
    pub fn decode<T: FromReflect>(
        &self,
        entity: Entity,
        name: &str,
        index: Option<usize>,
        registry: &TypeRegistry,
    ) -> Option<T> {
        let raw = component(self.ast.as_ref()?, entity, name)?;
        let value = match (index, &raw) {
            (None, v) => v,
            (Some(i), BsnValue::TupleStruct(tuple)) => tuple.values.get(i)?,
            _ => return None,
        };
        let reflected =
            jackdaw_bsn::bsn_value_to_reflect(value, std::any::TypeId::of::<T>(), registry, None)?;
        T::from_reflect(&*reflected)
    }
    pub fn entities_with<'a>(&'a self, name: &'a str) -> impl Iterator<Item = Entity> + 'a {
        self.ast.iter().flat_map(move |ast| {
            ast.ast_to_ecs.iter().filter_map(move |(node, entity)| {
                ast.find_patch_by_type_path(*node, name).map(|_| *entity)
            })
        })
    }
    pub fn is_changed(&self) -> bool {
        self.ast.as_ref().is_some_and(|a| a.is_changed())
    }
    pub fn stable_id(&self, entity: Entity) -> Option<u64> {
        let ast = self.ast.as_ref()?;
        ast.stable_id_of(ast.ast_for(entity)?)
    }
}

/// A validation copy. Only the final editor operator may update the live document.
pub struct SceneDraft {
    pub entity: Entity,
    pub baseline: String,
    copy: SceneBsnAst,
    patch: Entity,
}

impl SceneDraft {
    pub fn single(world: &World, component: &str) -> Result<Self, String> {
        let ast = world
            .get_resource::<SceneBsnAst>()
            .ok_or("No active scene document")?;
        let mut owners = ast
            .ast_to_ecs
            .iter()
            .filter(|(node, _)| ast.find_patch_by_type_path(**node, component).is_some());
        let (&node, &entity) = owners
            .next()
            .ok_or_else(|| format!("Missing {component}"))?;
        if owners.next().is_some() {
            return Err(format!("Multiple owners of {component}"));
        }
        let id = ast.stable_id_of(node).ok_or("Missing stable scene ID")?;
        let baseline = jackdaw_bsn::emit_scene(ast);
        let copy = jackdaw_bsn::parse_bsn_text(&baseline).map_err(|e| e.to_string())?;
        let patch = copy
            .node_by_stable_id(id)
            .and_then(|n| copy.find_patch_by_type_path(n, component))
            .ok_or("Cannot resolve component in draft")?;
        Ok(Self {
            entity,
            baseline,
            copy,
            patch,
        })
    }

    pub fn still_current(world: &World, entity: Entity, baseline: &str) -> bool {
        world.get_resource::<SceneBsnAst>().is_some_and(|ast| {
            ast.ast_for(entity).is_some() && jackdaw_bsn::emit_scene(ast) == baseline
        })
    }

    pub fn root(&mut self) -> Result<DraftFields<'_>, String> {
        let patch = self
            .copy
            .world
            .get_mut::<jackdaw_bsn::BsnPatch>(self.patch)
            .ok_or("Missing patch")?;
        let jackdaw_bsn::BsnPatch::Struct(data) = patch.into_inner() else {
            return Err("Expected a struct component".into());
        };
        Ok(DraftFields(data))
    }

    /// Remap component keys for the validation target, leaving string literals untouched.
    pub fn emit(&mut self, names: &[(&str, &str)]) -> Result<String, String> {
        use jackdaw_bsn::BsnPatch;
        let mut patches = self.copy.world.query::<&mut BsnPatch>();
        for mut patch in patches.iter_mut(&mut self.copy.world) {
            let path = match &mut *patch {
                BsnPatch::Type(p) => p,
                BsnPatch::Struct(s) => &mut s.type_path,
                BsnPatch::TupleStruct(t) => &mut t.type_path,
                _ => continue,
            };
            if let Some((_, new)) = names.iter().find(|(old, _)| *old == path.as_str()) {
                *path = (*new).into();
            }
        }
        jackdaw_bsn::emit_scene_checked(&self.copy).map_err(|e| e.to_string())
    }
}

pub struct DraftFields<'a>(&'a mut jackdaw_bsn::BsnStructData);
impl<'a> DraftFields<'a> {
    fn field(self, key: &str) -> Result<&'a mut BsnValue, String> {
        self.0
            .fields
            .0
            .iter_mut()
            .find(|f| f.name == key)
            .map(|f| &mut f.value)
            .ok_or_else(|| format!("Missing {key}"))
    }
    pub fn item(self, key: &str, index: usize) -> Result<Self, String> {
        let BsnValue::List(items) = self.field(key)? else {
            return Err(format!("Expected list {key}"));
        };
        let Some(BsnValue::Struct(data)) = items.get_mut(index) else {
            return Err(format!("Invalid {key}[{index}]"));
        };
        Ok(Self(data))
    }
    pub fn text(&self, key: &str) -> Result<&str, String> {
        match self
            .0
            .fields
            .0
            .iter()
            .find(|f| f.name == key)
            .map(|f| &f.value)
        {
            Some(BsnValue::String(s)) => Ok(s),
            _ => Err(format!("Expected string {key}")),
        }
    }
    pub fn nested(self, key: &str) -> Result<Self, String> {
        let BsnValue::Struct(data) = self.field(key)? else {
            return Err(format!("Expected struct {key}"));
        };
        Ok(Self(data))
    }
    /// Handle omitted zero values in compact documents.
    pub fn offset_f32(self, key: &str, delta: f64) -> Result<f64, String> {
        let fields = &mut self.0.fields.0;
        let f = fields.iter_mut().find(|f| f.name == key);
        let start = match f.as_ref().map(|f| &f.value) {
            Some(BsnValue::Float(n)) => *n,
            Some(BsnValue::Int(n)) => *n as f64,
            None => 0.,
            _ => return Err(format!("Non-numeric {key}")),
        };
        let value = f64::from((start + delta) as f32);
        if !value.is_finite() {
            return Err(format!("Out of range {key}"));
        }
        if let Some(f) = f {
            f.value = BsnValue::Float(value);
        } else {
            fields.push(jackdaw_bsn::BsnField {
                name: key.into(),
                value: BsnValue::Float(value),
            });
        }
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_preserves_live_scene_and_rejects_stale_or_invalid_edits() {
        let mut world = World::new();
        let entity = world.spawn_empty().id();
        let mut ast=jackdaw_bsn::parse_bsn_text(
            "bevy_ecs::hierarchy::Children [\n#Node\nexample::SceneNodeId(7)\nexample::Layout { entries: [ example::Record { recipe: \"example::Layout\", position: glam::Vec3 { y: 2.0 } } ] }\n]\n"
        ).unwrap();
        let node = ast.node_by_stable_id(7).unwrap();
        ast.ecs_to_ast.insert(entity, node);
        ast.ast_to_ecs.insert(node, entity);
        world.insert_resource(ast);
        let mut draft = SceneDraft::single(&world, "example::Layout").unwrap();
        assert!(draft.root().unwrap().item("entries", 1).is_err());
        let row = draft.root().unwrap().item("entries", 0).unwrap();
        assert_eq!(row.text("recipe").unwrap(), "example::Layout");
        assert_eq!(
            row.nested("position")
                .unwrap()
                .offset_f32("x", 1.25)
                .unwrap(),
            1.25
        );
        let output = draft.emit(&[("example::Layout", "other::Layout")]).unwrap();
        assert!(
            output.contains("other::Layout")
                && output.contains("\"example::Layout\"")
                && output.contains("1.25")
        );
        assert!(SceneDraft::still_current(&world, entity, &draft.baseline));
        world
            .resource_mut::<SceneBsnAst>()
            .ecs_to_ast
            .remove(&entity);
        assert!(!SceneDraft::still_current(&world, entity, &draft.baseline));
    }
    #[test]
    fn named_values_ignore_order_but_lists_preserve_it() {
        use AuthoredValue::{Int, List, Struct};
        let field = |name: &str, value| Field {
            name: name.into(),
            value: Int(value),
        };
        let named = |fields| {
            Struct(Named {
                type_path: "Test".into(),
                fields,
            })
        };
        let a = named(vec![field("a", 1), field("b", 2)]);
        assert_eq!(a, named(vec![field("b", 2), field("a", 1)]));
        assert_ne!(a, named(vec![field("a", 1), field("b", 3)]));
        assert_ne!(List(vec![Int(1), Int(2)]), List(vec![Int(2), Int(1)]));
    }
    use jackdaw_bsn::{BsnPatch, BsnPatches, BsnTupleStructData};
    #[test]
    fn snapshots_read_current_values_and_tuple_decoding_checks_bounds() {
        let mut world = World::new();
        let entity = world.spawn_empty().id();
        assert!(snapshot(&world, entity, "SceneNodeId").is_none());
        let mut ast = SceneBsnAst::default();
        let patch = ast
            .world
            .spawn(BsnPatch::TupleStruct(BsnTupleStructData {
                type_path: "SceneNodeId".into(),
                values: vec![BsnValue::Int(9)],
            }))
            .id();
        let node = ast.world.spawn(BsnPatches(vec![patch])).id();
        ast.ast_to_ecs.insert(node, entity);
        ast.ecs_to_ast.insert(entity, node);
        world.insert_resource(ast);
        let mut state = bevy::ecs::system::SystemState::<AuthoredComponents>::new(&mut world);
        let doc = state.get(&world).unwrap();
        assert_eq!(doc.stable_id(entity), Some(9));
        assert_eq!(
            doc.entities_with("SceneNodeId").collect::<Vec<_>>(),
            vec![entity]
        );
        let types = TypeRegistry::new();
        assert_eq!(
            doc.decode::<u64>(entity, "SceneNodeId", Some(0), &types),
            Some(9)
        );
        assert_eq!(
            doc.decode::<u64>(entity, "SceneNodeId", Some(1), &types),
            None
        );
        let (value, text) = doc.snapshot_with_text(entity, "SceneNodeId").unwrap();
        assert!(text.contains('9'));
        assert!(matches!(value, AuthoredValue::TupleStruct(_)));
        assert!(doc.snapshot(entity, "missing").is_none());
        let mut ast = world.resource_mut::<SceneBsnAst>();
        let mut edit = ast.world.get_mut::<BsnPatch>(patch).unwrap();
        let BsnPatch::TupleStruct(data) = &mut *edit else {
            panic!("expected tuple")
        };
        data.values[0] = BsnValue::Int(11);
        let AuthoredValue::TupleStruct(updated) = snapshot(&world, entity, "SceneNodeId").unwrap()
        else {
            panic!("expected tuple")
        };
        assert_eq!(updated.values, [AuthoredValue::Int(11)]);
        let AuthoredValue::TupleStruct(previous) = value else {
            panic!("expected tuple")
        };
        assert_eq!(previous.values, [AuthoredValue::Int(9)]);
    }
}
