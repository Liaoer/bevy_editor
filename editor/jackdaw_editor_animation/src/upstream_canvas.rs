//! Project upstream graph and state-machine assets onto the Jackdaw node canvas.
use std::collections::{HashMap, HashSet};

use bevy::{prelude::*, reflect::std_traits::ReflectDefault, ui_widgets::Activate};
use bevy_animation_bsn::upstream::engine::core::{
    animation_graph::{AnimationGraph, Edge, GraphInputPin, NodeId, SourcePin, TargetPin},
    animation_node::{AnimationNode, ReflectNodeLike, dyn_node_like::DynNodeLike},
    context::spec_context::{GraphSpec, NodeInput, NodeOutput, NodeSpec, SpecResources},
    edge_data::DataSpec,
    state_machine::high_level::{
        DirectTransition, DirectTransitionId, State, StateId, StateMachine, TransitionData,
        TransitionId, TransitionKind,
    },
};
use jackdaw_api::prelude::Operator;
use jackdaw_editor_core::{EditorEntity, status_bar};
use jackdaw_node_graph::{
    CanvasEdit, Connection, GraphCanvasView, GraphEditDelegate, GraphNode, GraphSelection,
    InstanceDescriptor, NodeGraph, NodePalette, NodeTypeDescriptor, NodeTypeRegistry, Terminal,
    TerminalDescriptor, TerminalDirection,
};

use crate::upstream_editor::{Draft, Workspace, commit};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Block {
    Input,
    Output,
    Node(NodeId),
    State(StateId),
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Input {
    Graph(TargetPin),
    State(StateId),
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Output {
    Graph(SourcePin),
    State(StateId),
}

#[derive(Component, Clone)]
struct BlockPorts {
    block: Block,
    inputs: Vec<Input>,
    outputs: Vec<Output>,
}

#[derive(Component, Clone)]
enum Wire {
    Graph(TargetPin),
    State(DirectTransitionId),
}

struct NodeView {
    ports: BlockPorts,
    position: Vec2,
    descriptor: NodeTypeDescriptor,
}

fn descriptor(id: &str, title: String) -> NodeTypeDescriptor {
    NodeTypeDescriptor {
        id: id.into(),
        display_name: title,
        category: "Upstream Animation".into(),
        accent_color: Color::srgb(0.27, 0.51, 0.7),
        inputs: Vec::new(),
        outputs: Vec::new(),
        body_components: Vec::new(),
    }
}

impl NodeView {
    fn new(block: Block, position: Vec2, id: &str, title: String) -> Self {
        Self {
            ports: BlockPorts {
                block,
                inputs: Vec::new(),
                outputs: Vec::new(),
            },
            position,
            descriptor: descriptor(id, title),
        }
    }

    fn terminal(label: impl Into<String>, data_type: String) -> TerminalDescriptor {
        TerminalDescriptor {
            label: label.into(),
            data_type,
            color: Color::srgb(0.39, 0.75, 0.86),
        }
    }

    fn input(&mut self, pin: Input, label: impl Into<String>, data_type: String) {
        self.ports.inputs.push(pin);
        self.descriptor
            .inputs
            .push(Self::terminal(label, data_type));
    }

    fn output(&mut self, pin: Output, label: impl Into<String>, data_type: String) {
        self.ports.outputs.push(pin);
        self.descriptor
            .outputs
            .push(Self::terminal(label, data_type));
    }
}

fn resources(world: &World) -> SpecResources<'_> {
    SpecResources {
        graph_assets: world.resource(),
        fsm_assets: world.resource(),
    }
}

fn graph_nodes(world: &World, graph: &AnimationGraph) -> Vec<NodeView> {
    let mut views = Vec::new();
    let mut input = NodeView::new(
        Block::Input,
        graph.editor_metadata.input_position,
        "upstream.input",
        "Inputs".into(),
    );
    for port in graph.io_spec.sorted_inputs() {
        let (source, pin, kind) = match port {
            NodeInput::Time(pin) => (SourcePin::InputTime(pin.clone()), pin, "Time".into()),
            NodeInput::Data(pin, spec) => {
                (SourcePin::InputData(pin.clone()), pin, format!("{spec:?}"))
            }
        };
        let label = match pin {
            GraphInputPin::Passthrough(name) => name,
            special => format!("{special:?}"),
        };
        input.output(Output::Graph(source), label, kind);
    }
    views.push(input);
    let mut output = NodeView::new(
        Block::Output,
        graph.editor_metadata.output_position,
        "upstream.output",
        "Outputs".into(),
    );
    for port in graph.io_spec.sorted_outputs() {
        match port {
            NodeOutput::Time => {
                output.input(Input::Graph(TargetPin::OutputTime), "Time", "Time".into())
            }
            NodeOutput::Data(pin, spec) => output.input(
                Input::Graph(TargetPin::OutputData(pin.clone())),
                pin,
                format!("{spec:?}"),
            ),
        }
    }
    views.push(output);
    for (id, node) in &graph.nodes {
        let position = graph
            .editor_metadata
            .node_positions
            .get(id)
            .copied()
            .unwrap_or_default();
        let title = if node.name.is_empty() {
            node.display_name()
        } else {
            node.name.clone()
        };
        let mut view = NodeView::new(
            Block::Node(*id),
            position,
            node.inner_ref().reflect_type_path(),
            title,
        );
        if let Ok(spec) = node.new_spec(resources(world)) {
            for port in spec.sorted_inputs() {
                match port {
                    NodeInput::Time(pin) => view.input(
                        Input::Graph(TargetPin::NodeTime(*id, pin.clone())),
                        pin,
                        "Time".into(),
                    ),
                    NodeInput::Data(pin, spec) => view.input(
                        Input::Graph(TargetPin::NodeData(*id, pin.clone())),
                        pin,
                        format!("{spec:?}"),
                    ),
                }
            }
            for port in spec.sorted_outputs() {
                match port {
                    NodeOutput::Time => view.output(
                        Output::Graph(SourcePin::NodeTime(*id)),
                        "Time",
                        "Time".into(),
                    ),
                    NodeOutput::Data(pin, spec) => view.output(
                        Output::Graph(SourcePin::NodeData(*id, pin.clone())),
                        pin,
                        format!("{spec:?}"),
                    ),
                }
            }
        }
        views.push(view);
    }
    views
}

fn state_nodes(fsm: &StateMachine) -> Vec<NodeView> {
    fsm.states
        .iter()
        .map(|(id, state)| {
            let position = fsm
                .editor_metadata
                .states
                .get(id)
                .copied()
                .unwrap_or_default();
            let title = if fsm.start_state == *id {
                format!("{} (entry)", state.label)
            } else {
                state.label.clone()
            };
            let mut view = NodeView::new(Block::State(*id), position, "upstream.state", title);
            view.input(Input::State(*id), "In", "Transition".into());
            view.output(Output::State(*id), "Out", "Transition".into());
            view
        })
        .collect()
}

fn palette(world: &World, draft: &Draft) -> NodeTypeRegistry {
    let mut palette = NodeTypeRegistry::default();
    match draft {
        Draft::Graph(_) => {
            let registry = world.resource::<AppTypeRegistry>().read();
            for registration in registry.iter() {
                if let (Some(factory), Some(default)) = (
                    registration.data::<ReflectNodeLike>(),
                    registration.data::<ReflectDefault>(),
                ) && let Ok(node) = factory.get_boxed(default.default())
                {
                    palette.register(descriptor(
                        registration.type_info().type_path(),
                        node.display_name(),
                    ));
                }
            }
        }
        Draft::Fsm(_) => palette.register(descriptor("upstream.state", "State".into())),
        Draft::Other(_) => {}
    }
    palette
}

pub(super) fn redraw(world: &mut World) {
    let workspace = world.resource::<Workspace>();
    let Some(draft) = workspace.draft.clone() else {
        return;
    };
    let title = workspace.path.clone().unwrap_or_default();
    let old = workspace.root;
    let view = old
        .and_then(|e| world.get::<GraphCanvasView>(e))
        .cloned()
        .unwrap_or_default();
    let selected: Vec<_> = world
        .resource::<GraphSelection>()
        .entities
        .iter()
        .filter_map(|&e| world.get::<BlockPorts>(e).map(|node| node.block))
        .collect();
    let views = match &draft {
        Draft::Graph(graph) => graph_nodes(world, graph),
        Draft::Fsm(fsm) => state_nodes(fsm),
        Draft::Other(_) => {
            world.resource_mut::<Inspector>().0 = None;
            return;
        }
    };
    let palette = palette(world, &draft);
    if let Some(old) = old
        && let Ok(entity) = world.get_entity_mut(old)
    {
        entity.despawn();
    }
    let root = world
        .spawn((
            NodeGraph { title },
            view,
            GraphEditDelegate(edit),
            NodePalette(palette),
            EditorEntity,
        ))
        .id();
    let mut inputs = HashMap::new();
    let mut outputs = HashMap::new();
    let mut selection = Vec::new();
    for view in views {
        let entity = world
            .spawn((
                GraphNode {
                    node_type: view.descriptor.id.clone(),
                    position: view.position,
                },
                ChildOf(root),
            ))
            .id();
        if selected.contains(&view.ports.block) {
            selection.push(entity);
        }
        for (direction, ports) in [
            (TerminalDirection::Input, &view.descriptor.inputs),
            (TerminalDirection::Output, &view.descriptor.outputs),
        ] {
            for (index, port) in ports.iter().enumerate() {
                world.spawn((
                    Terminal {
                        direction,
                        data_type: port.data_type.clone(),
                        label: port.label.clone(),
                        index: index as u32,
                    },
                    ChildOf(entity),
                ));
            }
        }
        for (index, input) in view.ports.inputs.iter().enumerate() {
            inputs.insert(input.clone(), (entity, index as u32));
        }
        for (index, output) in view.ports.outputs.iter().enumerate() {
            outputs.insert(output.clone(), (entity, index as u32));
        }
        world
            .entity_mut(entity)
            .insert((view.ports, InstanceDescriptor(view.descriptor)));
    }
    let mut connect = |input, output, wire| {
        let (Some(&(target_node, target_terminal)), Some(&(source_node, source_terminal))) =
            (inputs.get(&input), outputs.get(&output))
        else {
            return;
        };
        world.spawn((
            Connection {
                source_node,
                source_terminal,
                target_node,
                target_terminal,
            },
            wire,
            ChildOf(root),
        ));
    };
    match draft {
        Draft::Graph(graph) => {
            for (target, source) in graph.edges_inverted {
                connect(
                    Input::Graph(target.clone()),
                    Output::Graph(source),
                    Wire::Graph(target),
                );
            }
        }
        Draft::Fsm(fsm) => {
            for (id, edge) in fsm.transitions {
                connect(
                    Input::State(edge.target),
                    Output::State(edge.source),
                    Wire::State(id),
                );
            }
        }
        Draft::Other(_) => return,
    }
    world.resource_mut::<GraphSelection>().entities = selection;
    world.resource_mut::<Workspace>().root = Some(root);
}

fn add_node(world: &World, graph: &mut AnimationGraph, kind: &str, position: Vec2) -> bool {
    let registry = world.resource::<AppTypeRegistry>().read();
    let Some(registration) = registry.get_with_type_path(kind) else {
        return false;
    };
    let (Some(factory), Some(default)) = (
        registration.data::<ReflectNodeLike>(),
        registration.data::<ReflectDefault>(),
    ) else {
        return false;
    };
    let Ok(node) = factory.get_boxed(default.default()) else {
        return false;
    };
    let id = NodeId::from(uuid::Uuid::new_v4());
    graph.add_node(AnimationNode {
        id,
        name: node.display_name(),
        inner: DynNodeLike::new_boxed(node),
        should_debug: false,
    });
    graph.editor_metadata.set_node_position(id, position);
    true
}

fn remove_node(graph: &mut AnimationGraph, id: NodeId) {
    let targets: Vec<_> = graph.edges_inverted.iter().filter_map(|(target, source)| {
        let incident = matches!(target, TargetPin::NodeData(node, _) | TargetPin::NodeTime(node, _) if *node == id)
            || matches!(source, SourcePin::NodeData(node, _) | SourcePin::NodeTime(node) if *node == id);
        incident.then(|| target.clone())
    }).collect();
    for target in targets {
        graph.remove_edge_by_target(&target);
    }
    graph.remove_node(id);
}

fn creates_cycle(graph: &AnimationGraph, source: &SourcePin, target: &TargetPin) -> bool {
    let (
        SourcePin::NodeData(from, _) | SourcePin::NodeTime(from),
        TargetPin::NodeData(to, _) | TargetPin::NodeTime(to, _),
    ) = (source, target)
    else {
        return false;
    };
    let mut pending = vec![*to];
    let mut visited = HashSet::new();
    while let Some(node) = pending.pop() {
        if node == *from {
            return true;
        }
        if !visited.insert(node) {
            continue;
        }
        for (target, source) in &graph.edges_inverted {
            if matches!(source, SourcePin::NodeData(id, _) | SourcePin::NodeTime(id) if *id == node)
                && let TargetPin::NodeData(next, _) | TargetPin::NodeTime(next, _) = target
            {
                pending.push(*next);
            }
        }
    }
    false
}

fn edit(world: &mut World, root: Entity, action: CanvasEdit) {
    let workspace = world.resource::<Workspace>();
    if workspace.root != Some(root) {
        return;
    }
    let Some(mut draft) = workspace.draft.clone() else {
        return;
    };
    let block = |entity| {
        if world.get::<ChildOf>(entity)?.parent() != root {
            return None;
        }
        world.get::<BlockPorts>(entity)
    };
    match action {
        CanvasEdit::Add(kind, position) => match &mut draft {
            Draft::Graph(graph) => {
                if !add_node(world, graph, &kind, position) {
                    return;
                }
            }
            Draft::Fsm(fsm) if kind == "upstream.state" => {
                let id = StateId::from(uuid::Uuid::new_v4());
                if fsm.states.is_empty() {
                    fsm.set_start_state(id);
                }
                let label = (1..)
                    .map(|index| format!("State {index}"))
                    .find(|label| fsm.states.values().all(|state| &state.label != label))
                    .expect("a unique state label");
                fsm.add_state(State {
                    id,
                    label,
                    ..default()
                });
                fsm.editor_metadata.set_state_position(id, position);
                fsm.update_low_level_fsm();
            }
            _ => return,
        },
        CanvasEdit::Move(positions) => {
            for (entity, position) in positions {
                match (block(entity).map(|b| b.block), &mut draft) {
                    (Some(Block::Node(id)), Draft::Graph(graph)) => {
                        graph.editor_metadata.set_node_position(id, position)
                    }
                    (Some(Block::Input), Draft::Graph(graph)) => {
                        graph.editor_metadata.input_position = position
                    }
                    (Some(Block::Output), Draft::Graph(graph)) => {
                        graph.editor_metadata.output_position = position
                    }
                    (Some(Block::State(id)), Draft::Fsm(fsm)) => {
                        fsm.editor_metadata.set_state_position(id, position)
                    }
                    _ => {}
                }
            }
        }
        CanvasEdit::Connect(a, source, b, target) => {
            let (Some(source), Some(target)) = (
                block(a).and_then(|b| b.outputs.get(source as usize)),
                block(b).and_then(|b| b.inputs.get(target as usize)),
            ) else {
                return;
            };
            match (&mut draft, source, target) {
                (Draft::Graph(graph), Output::Graph(source), Input::Graph(target)) => {
                    graph.remove_edge_by_target(target);
                    let edge = Edge {
                        source: source.clone(),
                        target: target.clone(),
                    };
                    if graph.can_add_edge(edge, resources(world)).is_err() {
                        status_bar::notify_error(world, "The upstream ports cannot be connected.");
                        return;
                    }
                    if creates_cycle(graph, source, target) {
                        status_bar::notify_error(
                            world,
                            "The wire would create an animation cycle.",
                        );
                        return;
                    }
                    graph.add_edge(source.clone(), target.clone());
                    if graph.validate().is_err() {
                        status_bar::notify_error(
                            world,
                            "The wire would make the upstream graph invalid.",
                        );
                        return;
                    }
                }
                (Draft::Fsm(fsm), Output::State(source), Input::State(target)) => {
                    if source == target
                        || fsm
                            .transitions
                            .values()
                            .any(|edge| edge.source == *source && edge.target == *target)
                    {
                        return;
                    }
                    let transition = DirectTransition {
                        id: DirectTransitionId::from(uuid::Uuid::new_v4()),
                        source: *source,
                        target: *target,
                        ..default()
                    };
                    if fsm.add_transition_from_ui(transition).is_err() {
                        return;
                    }
                }
                _ => return,
            }
        }
        CanvasEdit::Disconnect(entities) => {
            for entity in entities {
                if world
                    .get::<ChildOf>(entity)
                    .is_none_or(|parent| parent.parent() != root)
                {
                    continue;
                }
                match (world.get::<Wire>(entity), &mut draft) {
                    (Some(Wire::Graph(target)), Draft::Graph(graph)) => {
                        graph.remove_edge_by_target(target);
                    }
                    (Some(Wire::State(id)), Draft::Fsm(fsm)) => {
                        let _ = fsm.delete_transition(*id);
                    }
                    _ => {}
                }
            }
        }
        CanvasEdit::Delete(entities) => {
            for entity in entities {
                match (block(entity).map(|b| b.block), &mut draft) {
                    (Some(Block::Node(id)), Draft::Graph(graph)) => remove_node(graph, id),
                    (Some(Block::State(id)), Draft::Fsm(fsm)) => {
                        let _ = fsm.delete_state(id);
                        if fsm.start_state == id
                            && let Some(&entry) = fsm.states.keys().min()
                        {
                            fsm.set_start_state(entry);
                            fsm.update_low_level_fsm();
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    commit(world, draft);
}

#[derive(Component)]
pub(super) struct Properties;

#[derive(Component, Clone)]
enum Field {
    GraphSpec,
    GraphDefaults,
    FsmSpec,
    Name(NodeId),
    Node(NodeId, String),
    StateLabel(StateId),
    StateGraph(StateId),
    AllowAnyState(StateId),
    Transition(TransitionId, TransitionField),
    Source,
}

#[derive(Clone, Copy)]
enum TransitionField {
    Graph,
    Time,
    IgnoreExternalEvents,
    ResetTargetState,
}

fn field(world: &mut World, parent: Entity, key: Field, label: &str, value: String) {
    use jackdaw_feathers::text_edit::{TextEditProps, text_edit};
    let multiline = matches!(
        key,
        Field::Source | Field::GraphSpec | Field::GraphDefaults | Field::FsmSpec
    );
    let row = world
        .spawn((
            Node {
                align_items: AlignItems::Center,
                flex_direction: if multiline {
                    FlexDirection::Column
                } else {
                    FlexDirection::Row
                },
                column_gap: px(6.),
                ..default()
            },
            ChildOf(parent),
        ))
        .id();
    world.spawn((Text::new(label.to_owned()), ChildOf(row)));
    let props = TextEditProps::default()
        .with_default_value(value)
        .allow_empty();
    let props = if multiline { props.multiline() } else { props };
    world.spawn((key, text_edit(props), ChildOf(row)));
}

fn transition_fields(
    world: &mut World,
    host: Entity,
    id: TransitionId,
    graph_label: &str,
    transition: &TransitionData,
) {
    let (graph, time) = match &transition.kind {
        TransitionKind::Immediate => (String::new(), String::new()),
        TransitionKind::Graph { graph, timed } => (
            graph.path().map(ToString::to_string).unwrap_or_default(),
            timed.map(|time| time.to_string()).unwrap_or_default(),
        ),
    };
    field(
        world,
        host,
        Field::Transition(id, TransitionField::Graph),
        graph_label,
        graph,
    );
    if matches!(transition.kind, TransitionKind::Graph { .. }) {
        field(
            world,
            host,
            Field::Transition(id, TransitionField::Time),
            "Seconds",
            time,
        );
    }
    field(
        world,
        host,
        Field::Transition(id, TransitionField::IgnoreExternalEvents),
        "Ignore external events",
        transition.ignore_external_events.to_string(),
    );
    field(
        world,
        host,
        Field::Transition(id, TransitionField::ResetTargetState),
        "Reset target state",
        transition.reset_target_state.to_string(),
    );
}

fn reflected_fields(world: &World, node: &AnimationNode) -> Vec<(String, String)> {
    use bevy::reflect::{ReflectRef, serde::TypedReflectSerializer};
    let ReflectRef::Struct(data) = node.inner_ref().reflect_ref() else {
        return Vec::new();
    };
    let registry = world.resource::<AppTypeRegistry>().read();
    (0..data.field_len())
        .filter_map(|index| {
            let name = data.name_at(index)?.to_owned();
            let value = data.field_at(index)?;
            let text = asset_path(value)
                .or_else(|| ron::to_string(&TypedReflectSerializer::new(value, &registry)).ok())?;
            Some((name, text))
        })
        .collect()
}

macro_rules! upstream_handles {
    ($operation:ident) => {
        $operation!(
            AnimationGraph,
            StateMachine,
            bevy_animation_bsn::upstream::engine::core::animation_clip::GraphClip,
            bevy_animation_bsn::upstream::engine::core::skeleton::Skeleton,
            bevy_animation_bsn::upstream::engine::core::ragdoll::definition::Ragdoll,
            bevy_animation_bsn::upstream::engine::core::ragdoll::bone_mapping::RagdollBoneMap,
        )
    };
}

fn asset_path(value: &dyn PartialReflect) -> Option<String> {
    macro_rules! get_path {
        ($($kind:ty),+ $(,)?) => {
            $(if let Some(handle) = value.try_downcast_ref::<Handle<$kind>>() {
                return Some(handle.path().map(ToString::to_string).unwrap_or_default());
            })+
        };
    }
    upstream_handles!(get_path);
    None
}

fn set_asset_path(value: &mut dyn PartialReflect, server: &AssetServer, path: &str) -> bool {
    macro_rules! set_path {
        ($($kind:ty),+ $(,)?) => {
            $(if let Some(handle) = value.try_downcast_mut::<Handle<$kind>>() {
                *handle = if path.trim().is_empty() { default() } else { server.load(path.to_owned()) };
                return true;
            })+
        };
    }
    upstream_handles!(set_path);
    false
}

#[derive(Resource, Default)]
struct Inspector(Option<(Entity, Option<Entity>, Option<String>)>);

pub(super) fn sync_properties(world: &mut World) {
    use jackdaw_feathers::button::{ButtonOperatorCall, ButtonProps, ButtonSize, button};

    let Some(host) = world
        .query_filtered::<Entity, With<Properties>>()
        .iter(world)
        .next()
    else {
        return;
    };
    let selected = world
        .resource::<GraphSelection>()
        .entities
        .iter()
        .copied()
        .find(|&e| world.get::<BlockPorts>(e).is_some());
    let workspace = world.resource::<Workspace>();
    let signature = (host, selected, workspace.path.clone());
    if world.resource::<Inspector>().0.as_ref() == Some(&signature) {
        return;
    }
    let draft = workspace.draft.clone();
    world.resource_mut::<Inspector>().0 = Some(signature);
    for child in world
        .get::<Children>(host)
        .into_iter()
        .flat_map(|c| c.iter())
        .collect::<Vec<_>>()
    {
        world.entity_mut(child).despawn();
    }
    match (
        draft,
        selected.and_then(|e| world.get::<BlockPorts>(e).map(|n| n.block)),
    ) {
        (Some(Draft::Graph(graph)), Some(Block::Input | Block::Output)) => {
            let format = ron::ser::PrettyConfig::default();
            if let Ok(spec) = ron::ser::to_string_pretty(&graph.io_spec, format.clone()) {
                field(world, host, Field::GraphSpec, "Inputs and outputs", spec);
            }
            if let Ok(defaults) = ron::ser::to_string_pretty(&graph.default_data, format) {
                field(
                    world,
                    host,
                    Field::GraphDefaults,
                    "Input defaults",
                    defaults,
                );
            }
        }
        (Some(Draft::Graph(graph)), Some(Block::Node(id))) => {
            let Some(node) = graph.nodes.get(&id) else {
                return;
            };
            let fields = reflected_fields(world, node);
            field(world, host, Field::Name(id), "Name", node.name.clone());
            for (name, value) in fields {
                field(world, host, Field::Node(id, name.clone()), &name, value);
            }
        }
        (Some(Draft::Fsm(fsm)), None) => {
            if let Ok(spec) =
                ron::ser::to_string_pretty(&fsm.node_spec, ron::ser::PrettyConfig::default())
            {
                field(world, host, Field::FsmSpec, "State machine ports", spec);
            }
        }
        (Some(Draft::Fsm(fsm)), Some(Block::State(id))) => {
            let Some(state) = fsm.states.get(&id) else {
                return;
            };
            field(
                world,
                host,
                Field::StateLabel(id),
                "State",
                state.label.clone(),
            );
            field(
                world,
                host,
                Field::StateGraph(id),
                "Graph",
                state
                    .graph
                    .path()
                    .map(ToString::to_string)
                    .unwrap_or_default(),
            );
            world.spawn((
                button(ButtonProps::new("Play state").with_size(ButtonSize::MD)),
                ButtonOperatorCall::new(crate::upstream_editor::UpstreamPreviewOp::ID)
                    .with_param("state", state.label.clone()),
                ChildOf(host),
            ));
            if fsm.start_state != id {
                let state_id = id;
                world
                    .spawn((
                        button(ButtonProps::new("Set entry").with_size(ButtonSize::MD)),
                        ChildOf(host),
                    ))
                    .observe(move |_: On<Activate>, mut commands: Commands| {
                        commands.queue(move |world: &mut World| {
                            let draft = world.resource::<Workspace>().draft.clone();
                            if let Some(Draft::Fsm(mut fsm)) = draft
                                && fsm.states.contains_key(&state_id)
                            {
                                fsm.set_start_state(state_id);
                                fsm.update_low_level_fsm();
                                commit(world, Draft::Fsm(fsm));
                            }
                        });
                    });
            }
            field(
                world,
                host,
                Field::AllowAnyState(id),
                "Transition from any state",
                state.state_transition.is_some().to_string(),
            );
            if let Some(transition) = &state.state_transition {
                transition_fields(
                    world,
                    host,
                    TransitionId::State(id),
                    "Any state transition graph",
                    transition,
                );
            }
            for transition in fsm.transitions.values().filter(|edge| edge.source == id) {
                let destination = fsm
                    .states
                    .get(&transition.target)
                    .map(|target| target.label.as_str())
                    .unwrap_or("State");
                transition_fields(
                    world,
                    host,
                    TransitionId::Direct(transition.id),
                    &format!("Graph to {destination}"),
                    &transition.data,
                );
            }
        }
        (Some(Draft::Other(document)), _) => {
            field(
                world,
                host,
                Field::Source,
                "Upstream asset",
                document.source().to_owned(),
            );
        }
        _ => {}
    }
}

fn apply_node_field(
    world: &World,
    node: &mut AnimationNode,
    name: &str,
    text: &str,
) -> Result<(), String> {
    use bevy::reflect::{ReflectMut, serde::TypedReflectDeserializer};
    use serde::de::DeserializeSeed;
    let ReflectMut::Struct(data) = (&mut **node.inner).reflect_mut() else {
        return Err("The node does not expose editable fields.".into());
    };
    let value = data.field_mut(name).ok_or("Unknown node field.")?;
    if set_asset_path(value, world.resource::<AssetServer>(), text) {
        return Ok(());
    }
    let info = value
        .get_represented_type_info()
        .ok_or("The node field has no reflected type.")?;
    let registry = world.resource::<AppTypeRegistry>().read();
    let registration = registry
        .get(info.type_id())
        .ok_or("The node field is not registered.")?;
    let mut de = ron::de::Deserializer::from_str(text).map_err(|e| e.to_string())?;
    let edited = TypedReflectDeserializer::new(registration, &registry)
        .deserialize(&mut de)
        .map_err(|e| e.to_string())?;
    de.end().map_err(|e| e.to_string())?;
    value
        .try_apply(edited.as_partial_reflect())
        .map_err(|e| e.to_string())
}

fn apply_field(world: &mut World, key: Field, text: String) -> Result<(), String> {
    use bevy_animation_bsn::upstream::{UpstreamAnimationDocument, UpstreamAssetKind};
    use std::path::Path;

    let workspace = world.resource::<Workspace>();
    let Some(mut draft) = workspace.draft.clone() else {
        return Ok(());
    };
    let server = world.resource::<AssetServer>();
    match (key, &mut draft) {
        (Field::FsmSpec, Draft::Fsm(fsm)) => {
            fsm.set_input_spec(ron::from_str::<NodeSpec>(&text).map_err(|e| e.to_string())?);
            world.resource_mut::<Inspector>().0 = None;
        }
        (Field::GraphSpec, Draft::Graph(graph)) => {
            graph.io_spec = ron::from_str::<GraphSpec>(&text).map_err(|e| e.to_string())?;
            if graph.validate_edges(resources(world)).is_err() {
                return Err("Disconnect wires whose ports or types will change first.".into());
            }
            graph.default_data.retain(|key, value| {
                graph.io_spec.get_input_data(key) == Some(DataSpec::from(value as &_))
            });
        }
        (Field::GraphDefaults, Draft::Graph(graph)) => {
            let defaults = ron::from_str(&text).map_err(|e| e.to_string())?;
            graph.default_data = defaults;
            if graph.default_data.iter().any(|(key, value)| {
                graph.io_spec.get_input_data(key) != Some(DataSpec::from(value))
            }) {
                return Err("Each default must match an input name and type.".into());
            }
        }
        (Field::Name(id), Draft::Graph(graph)) => {
            graph.nodes.get_mut(&id).ok_or("Unknown node.")?.name = text;
        }
        (Field::Node(id, name), Draft::Graph(graph)) => {
            apply_node_field(
                world,
                graph.nodes.get_mut(&id).ok_or("Unknown node.")?,
                &name,
                &text,
            )?;
        }
        (Field::StateLabel(id), Draft::Fsm(fsm)) => {
            if text.trim().is_empty()
                || fsm
                    .states
                    .values()
                    .any(|state| state.id != id && state.label == text)
            {
                return Err("Choose a unique state name.".into());
            }
            fsm.states.get_mut(&id).ok_or("Unknown state.")?.label = text;
            fsm.update_low_level_fsm();
        }
        (Field::StateGraph(id), Draft::Fsm(fsm)) => {
            if UpstreamAssetKind::from_path(Path::new(&text)) != Some(UpstreamAssetKind::Graph) {
                return Err("Choose an upstream graph asset.".into());
            }
            fsm.states.get_mut(&id).ok_or("Unknown state.")?.graph = server.load(text);
            fsm.update_low_level_fsm();
        }
        (Field::AllowAnyState(id), Draft::Fsm(fsm)) => {
            let state = fsm.states.get_mut(&id).ok_or("Unknown state.")?;
            if parse_flag(&text)? {
                state
                    .state_transition
                    .get_or_insert_with(TransitionData::default);
            } else {
                state.state_transition = None;
            }
            fsm.update_low_level_fsm();
        }
        (Field::Transition(id, setting), Draft::Fsm(fsm)) => {
            let data = match id {
                TransitionId::State(id) => fsm
                    .states
                    .get_mut(&id)
                    .and_then(|state| state.state_transition.as_mut()),
                TransitionId::Direct(id) => fsm.transitions.get_mut(&id).map(|edge| &mut edge.data),
                TransitionId::Fallback => None,
            }
            .ok_or("Unknown transition.")?;
            apply_transition(data, setting, &text, server)?;
            fsm.update_low_level_fsm();
        }
        (Field::Source, Draft::Other(document)) => {
            let path = workspace
                .path
                .as_deref()
                .ok_or("No animation asset is open.")?;
            let kind =
                UpstreamAssetKind::from_path(Path::new(path)).ok_or("Invalid animation path.")?;
            *document = UpstreamAnimationDocument::new(kind, text).map_err(|e| e.to_string())?;
        }
        _ => return Ok(()),
    }
    commit(world, draft);
    Ok(())
}

fn parse_flag(text: &str) -> Result<bool, String> {
    text.trim()
        .parse()
        .map_err(|_| "Enter true or false.".into())
}

fn apply_transition(
    data: &mut TransitionData,
    field: TransitionField,
    value: &str,
    server: &AssetServer,
) -> Result<(), String> {
    use bevy_animation_bsn::upstream::UpstreamAssetKind;
    use std::path::Path;

    let text = value.trim();
    match field {
        TransitionField::Graph if text.is_empty() => data.kind = TransitionKind::Immediate,
        TransitionField::Graph => {
            if UpstreamAssetKind::from_path(Path::new(text)) != Some(UpstreamAssetKind::Graph) {
                return Err("Choose an upstream transition graph asset.".into());
            }
            let timed = match &data.kind {
                TransitionKind::Graph { timed, .. } => *timed,
                _ => None,
            };
            data.kind = TransitionKind::Graph {
                graph: server.load(text.to_owned()),
                timed,
            };
        }
        TransitionField::Time => {
            let TransitionKind::Graph { timed, .. } = &mut data.kind else {
                return Err("Choose a transition graph before setting its duration.".into());
            };
            *timed = if text.is_empty() {
                None
            } else {
                let seconds = text
                    .parse::<f32>()
                    .map_err(|_| "Enter a transition duration in seconds.")?;
                if !seconds.is_finite() || seconds <= 0.0 {
                    return Err("A timed transition needs a positive duration.".into());
                }
                Some(seconds)
            };
        }
        TransitionField::IgnoreExternalEvents => data.ignore_external_events = parse_flag(text)?,
        TransitionField::ResetTargetState => data.reset_target_state = parse_flag(text)?,
    }
    Ok(())
}

fn edit_property(
    event: On<jackdaw_feathers::text_edit::TextEditCommitEvent>,
    fields: Query<&Field>,
    mut commands: Commands,
) {
    let Ok(key) = fields.get(event.entity) else {
        return;
    };
    let key = key.clone();
    let text = event.text.clone();
    commands.queue(move |world: &mut World| {
        if let Err(error) = apply_field(world, key, text) {
            status_bar::notify_error(world, error);
        }
    });
}

pub(super) fn plugin(app: &mut App) {
    app.init_resource::<Inspector>().add_observer(edit_property);
}
