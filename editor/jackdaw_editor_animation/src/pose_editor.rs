//! Document-owned pose editing on the shared Jackdaw canvas.
use crate::{
    AnimationGraphDoc, AnimationPanelState,
    graph_doc::{GraphStateNode, commit_graph_edit, parse_clip_ref},
};
use bevy::{picking::events::PointerClick, prelude::*};
use jackdaw_animation_runtime::graph::{pose::*, *};
use jackdaw_api::prelude::*;
use jackdaw_editor_core::status_bar::notify_error;
use jackdaw_feathers::{
    button::{ButtonOperatorCall, ButtonProps, ButtonSize, button},
    text_edit::{TextEditCommitEvent, TextEditProps, text_edit},
};
use jackdaw_node_graph::*;
mod bezier;

#[derive(Component)]
pub(super) struct Inspector;
#[derive(Component)]
struct CanvasRoot;
#[derive(Component)]
struct Fit;
fn fit_canvas(
    pending: Query<(Entity, &Children, &mut GraphCanvasView), With<Fit>>,
    viewports: Query<(&GraphCanvasViewport, &ComputedNode)>,
    nodes: Query<&GraphNode>,
    views: Query<(&GraphNodeView, &ComputedNode)>,
    mut commands: Commands,
) {
    for (root, children, mut view) in pending {
        let Some((_, n)) = viewports
            .iter()
            .find(|(vp, n)| vp.graph == root && n.size().min_element() > 1.)
        else {
            continue;
        };
        let size = n.size() * n.inverse_scale_factor();
        let mut min = Vec2::splat(f32::INFINITY);
        let mut max = Vec2::splat(f32::NEG_INFINITY);
        let mut ready = true;
        for child in children.iter() {
            let Ok(node) = nodes.get(child) else { continue };
            let Some((_, n)) = views
                .iter()
                .find(|(v, n)| v.0 == child && n.size().min_element() > 0.)
            else {
                ready = false;
                break;
            };
            min = min.min(node.position);
            max = max.max(node.position + n.size() * n.inverse_scale_factor());
        }
        if !ready {
            continue;
        }
        if max.is_finite() {
            view.zoom = ((size - Vec2::splat(24.)) / (max - min).max(Vec2::ONE))
                .min_element()
                .clamp(0.25, 1.);
            view.offset = (size - (max - min) * view.zoom) * 0.5 - min * view.zoom;
        }
        commands.entity(root).remove::<Fit>();
    }
}
#[derive(Component)]
/// Stable asset ID carried by an editable pose canvas node.
pub struct PoseNodeId(pub u32);
#[derive(Resource, Default)]
pub(super) struct Workspace {
    pub(super) root: Option<Entity>,
    path: String,
    graph: String,
    state: String,
    drawn: Option<PoseGraph>,
    selection: Option<u32>,
    properties: Option<(Option<u32>, Entity)>,
}
#[operator(
    id = "animation.pose.edit",
    label = "Edit pose graph",
    description = "Edit the pose produced by an animation state.",
    allows_undo = false,
    params(state(String), graph(String), action(String), kind(String))
)]
pub(crate) fn pose_edit(
    params: In<OperatorParameters>,
    mut commands: Commands,
) -> Option<OperatorResult> {
    let state = params.as_str("state").map(str::to_owned);
    let graph = params.as_str("graph").map(str::to_owned);
    let action = params.as_str("action").unwrap_or("open").to_owned();
    let kind = params.as_str("kind").unwrap_or("").to_owned();
    commands.queue(move |w: &mut World| match action.as_str() {
        "open" => {
            if let Some(state) = state {
                open(w, &state);
            } else if let Some(graph) = graph {
                navigate(w, graph);
            }
        }
        "fit" => {
            if let Some(root) = w.resource::<Workspace>().root {
                w.entity_mut(root).insert(Fit);
            }
        }
        "remove_sample" => {
            let id = selected(w);
            graph_edit(w, "Remove pose sample", |g| {
                if let Some(n) = g.nodes.iter_mut().find(|n| Some(n.id) == id)
                    && let PoseNodeKind::Blend1d(ps) | PoseNodeKind::Blend2d(ps) = &mut n.kind
                {
                    ps.retain(|p| p.port != kind);
                    g.links.retain(|l| Some(l.to) != id || l.port != kind);
                }
            });
        }
        "back" => close(w),
        "copy" => copy(w),
        "paste" => paste(w),
        "bezier" => bezier::insert(w),
        "remove_bezier" => bezier::remove(w),
        "assign" => {
            if let Some(state) = state
                && let Some(graph) = graph
                && w.resource::<AnimationGraphDoc>()
                    .def
                    .pose_graphs
                    .iter()
                    .any(|g| g.name == graph)
            {
                commit_graph_edit(w, "Use pose subgraph", |d| {
                    if let Some(s) = d.states.iter_mut().find(|s| s.name == state) {
                        s.motion = AnimationMotion::PoseGraph(graph.clone());
                        s.blend_overlay = None;
                    }
                });
                open(w, &state);
            }
        }
        "save" => {
            crate::graph_doc::write_graph_file(w);
        }
        "add" => add_node(w, &kind, Vec2::new(100., 100.)),
        "sample" => edit_selected(w, "Add pose sample", |n| {
            if let PoseNodeKind::Blend1d(ps) | PoseNodeKind::Blend2d(ps) = &mut n.kind {
                let i = (0..)
                    .find(|i| !ps.iter().any(|p| p.port == format!("sample{i}")))
                    .unwrap();
                let x = ps.iter().map(|p| p.position.x).fold(0., f32::max) + 1.;
                ps.push(PoseSample {
                    port: format!("sample{i}"),
                    position: Vec2::new(x, 0.),
                    ..default()
                });
            }
        }),
        "new" => {
            let name = unique(w, "Subgraph");
            let mut g = PoseGraph {
                name: name.clone(),
                ..default()
            };
            g.add(PoseNodeKind::Output, Vec2::new(300., 100.));
            commit_graph_edit(w, "New pose subgraph", |d| d.pose_graphs.push(g));
            navigate(w, name);
        }
        _ => {}
    });
    Some(OperatorResult::Finished)
}
fn unique(w: &World, base: &str) -> String {
    let d = w.resource::<AnimationGraphDoc>();
    if !d.def.pose_graphs.iter().any(|g| g.name == base) {
        return base.into();
    }
    (2..)
        .map(|i| format!("{base} {i}"))
        .find(|s| !d.def.pose_graphs.iter().any(|g| g.name == *s))
        .unwrap()
}
fn open(w: &mut World, state: &str) {
    let d = w.resource::<AnimationGraphDoc>();
    let Some(st) = d.state(state).cloned() else {
        return;
    };
    let name = if let AnimationMotion::PoseGraph(name) = st.motion {
        name
    } else {
        let name = unique(w, state);
        let graph = PoseGraph::from_state(&st, name.clone());
        commit_graph_edit(w, "Edit state as pose nodes", |d| {
            let s = d.states.iter_mut().find(|s| s.name == state).unwrap();
            s.motion = AnimationMotion::PoseGraph(name.clone());
            s.blend_overlay = None;
            d.pose_graphs.push(graph);
        });
        name
    };
    w.resource_mut::<Workspace>().state = state.into();
    navigate(w, name);
}
fn navigate(w: &mut World, graph: String) {
    let d = w.resource::<AnimationGraphDoc>();
    let Some(path) = d.path.clone() else { return };
    if !d.def.pose_graphs.iter().any(|g| g.name == graph) {
        return;
    }
    let mut ws = w.resource_mut::<Workspace>();
    ws.path = path;
    ws.graph = graph;
    ws.drawn = None;
    ws.selection = None;
    ws.properties = None;
}
// The document owns the live preview across both canvases. Navigating back
// from a pose graph must not put the on-disk definition back on the rig.
#[derive(Resource, Default)]
struct LivePreview {
    active: Option<Preview>,
    checked: Option<AnimationGraphDef>,
    diagnostic: String,
}
struct Preview {
    path: String,
    rig: Entity,
    original: Handle<AnimationGraphAsset>,
    draft: Handle<AnimationGraphAsset>,
}
fn return_preview(w: &mut World) {
    if let Some(p) = w.resource_mut::<LivePreview>().active.take()
        && w.get::<AnimationGraphSource>(p.rig)
            .is_some_and(|s| s.0 == p.draft)
    {
        let assets = w.resource::<Assets<AnimationGraphAsset>>();
        let same = assets
            .get(&p.original)
            .zip(assets.get(&p.draft))
            .is_some_and(|(a, b)| a.def.same_playback_as(&b.def));
        if !same {
            w.entity_mut(p.rig).remove::<(
                AnimationGraphBound,
                jackdaw_animation_runtime::AnimationSources,
            )>();
        }
        w.entity_mut(p.rig).insert(AnimationGraphSource(p.original));
    }
}
fn sync_preview(w: &mut World, changed: bool) {
    let doc = w.resource::<AnimationGraphDoc>();
    let dirty = doc.dirty;
    let rig = dirty
        .then(|| crate::graph_window::graph_preview_target(w))
        .flatten();
    if w.resource::<LivePreview>()
        .active
        .as_ref()
        .is_some_and(|p| {
            Some(p.rig) != rig
                || w.resource::<AnimationGraphDoc>().path.as_ref() != Some(&p.path)
                || !w
                    .get::<AnimationGraphSource>(p.rig)
                    .is_some_and(|s| s.0 == p.draft)
        })
    {
        return_preview(w);
    }
    let Some(rig) = rig else { return };
    let live = w.resource::<LivePreview>();
    if !live.diagnostic.is_empty() {
        return;
    }
    let doc = w.resource::<AnimationGraphDoc>();
    if let Some(p) = &live.active {
        if changed
            && let Some(asset) = w.resource::<Assets<AnimationGraphAsset>>().get(&p.draft)
            && !asset.def.same_playback_as(&doc.def)
        {
            let draft = p.draft.clone();
            let def = doc.def.clone();
            w.resource_mut::<Assets<AnimationGraphAsset>>()
                .get_mut(&draft)
                .unwrap()
                .def = def;
        }
    } else if let Some(path) = doc.path.as_deref()
        && let Some(original) = w.get::<AnimationGraphSource>(rig).map(|s| s.0.clone())
        && w.get::<AnimationGraphFile>(rig)
            .and_then(|f| f.asset_for(path))
            == Some(original.id())
    {
        if w.resource::<Assets<AnimationGraphAsset>>()
            .get(&original)
            .is_none_or(|a| a.def.same_playback_as(&doc.def))
        {
            return;
        }
        let path = path.to_owned();
        let def = doc.def.clone();
        let draft = w
            .resource_mut::<Assets<AnimationGraphAsset>>()
            .add(AnimationGraphAsset { def });
        w.entity_mut(rig)
            .remove::<(
                AnimationGraphBound,
                jackdaw_animation_runtime::AnimationSources,
            )>()
            .insert(AnimationGraphSource(draft.clone()));
        w.resource_mut::<LivePreview>().active = Some(Preview {
            path,
            rig,
            original,
            draft,
        });
    }
}
fn close(w: &mut World) {
    let root = w.resource_mut::<Workspace>().root.take();
    if let Some(e) = root
        && let Ok(e) = w.get_entity_mut(e)
    {
        e.despawn();
    }
    *w.resource_mut::<Workspace>() = default();
}
fn double_click(
    e: On<PointerClick>,
    views: Query<&GraphNodeView>,
    states: Query<&GraphStateNode>,
    ids: Query<&PoseNodeId>,
    ws: Res<Workspace>,
    mut c: Commands,
) {
    if e.count != 2 {
        return;
    }
    let Ok(view) = views.get(e.entity) else {
        return;
    };
    if let Ok(state) = states.get(view.0) {
        let name = state.0.clone();
        c.queue(move |w: &mut World| open(w, &name));
    } else if let Ok(id) = ids.get(view.0)
        && let Some(PoseNode {
            kind: PoseNodeKind::Subgraph(name),
            ..
        }) = ws
            .drawn
            .as_ref()
            .and_then(|g| g.nodes.iter().find(|n| n.id == id.0))
    {
        let name = name.clone();
        c.queue(move |w: &mut World| navigate(w, name));
    }
}
fn graph_edit(w: &mut World, label: &'static str, edit: impl FnOnce(&mut PoseGraph)) {
    let name = w.resource::<Workspace>().graph.clone();
    commit_graph_edit(w, label, |d| {
        if let Some(g) = d.pose_graphs.iter_mut().find(|g| g.name == name) {
            edit(g);
        }
    });
}
#[derive(Default, Resource)]
struct Clipboard {
    nodes: Vec<PoseNode>,
    links: Vec<PoseLink>,
}
fn copy(w: &mut World) {
    let ids: Vec<_> = w
        .resource::<GraphSelection>()
        .entities
        .iter()
        .filter_map(|e| w.get::<PoseNodeId>(*e).map(|n| n.0))
        .collect();
    if ids.is_empty() {
        return;
    }
    let ws = w.resource::<Workspace>();
    let Some(g) = w
        .resource::<AnimationGraphDoc>()
        .def
        .pose_graphs
        .iter()
        .find(|g| g.name == ws.graph)
    else {
        return;
    };
    w.insert_resource(Clipboard {
        nodes: g
            .nodes
            .iter()
            .filter(|n| ids.contains(&n.id))
            .cloned()
            .collect(),
        links: g
            .links
            .iter()
            .filter(|l| ids.contains(&l.from) && ids.contains(&l.to))
            .cloned()
            .collect(),
    });
}
fn paste(w: &mut World) {
    let c = w.resource::<Clipboard>();
    let nodes = c.nodes.clone();
    let links = c.links.clone();
    graph_edit(w, "Paste pose nodes", |g| {
        let mut ids = std::collections::HashMap::new();
        for n in nodes {
            ids.insert(n.id, g.add(n.kind, n.position + Vec2::splat(35.)));
        }
        for l in links {
            g.link(ids[&l.from], ids[&l.to], &l.port);
        }
    });
}
fn selected(w: &World) -> Option<u32> {
    w.resource::<GraphSelection>()
        .entities
        .iter()
        .find_map(|e| w.get::<PoseNodeId>(*e).map(|s| s.0))
}
fn edit_selected(w: &mut World, label: &'static str, edit: impl FnOnce(&mut PoseNode)) {
    if let Some(id) = selected(w) {
        graph_edit(w, label, |g| {
            if let Some(n) = g.nodes.iter_mut().find(|n| n.id == id) {
                edit(n);
            }
        });
    }
}
const TYPES: [(&str, &str); 7] = [
    ("pose.clip", "Clip"),
    ("pose.float", "Float"),
    ("pose.line", "1D Blend"),
    ("pose.plane", "2D Blend"),
    ("pose.override", "Subtree Override"),
    ("pose.subgraph", "Subgraph"),
    ("pose.output", "Output"),
];
fn tag(k: &PoseNodeKind) -> usize {
    match k {
        PoseNodeKind::Clip(_) => 0,
        PoseNodeKind::Float(_) => 1,
        PoseNodeKind::Blend1d(_) => 2,
        PoseNodeKind::Blend2d(_) => 3,
        PoseNodeKind::Override { .. } => 4,
        PoseNodeKind::Subgraph(_) => 5,
        PoseNodeKind::Output => 6,
        PoseNodeKind::Extension(_) => unreachable!("extension descriptors have their own key"),
    }
}
fn add_node(w: &mut World, kind: &str, pos: Vec2) {
    let panel = w.resource::<AnimationPanelState>();
    let d = w.resource::<AnimationGraphDoc>();
    let ws = w.resource::<Workspace>();
    let sample = |i, x, y| PoseSample {
        port: format!("sample{i}"),
        position: Vec2::new(x, y),
        ..default()
    };
    let node = match kind {
        "pose.clip" => PoseNodeKind::Clip(AnimationClipRef {
            source: panel.file.clone().unwrap_or_default(),
            clip: panel.clip.clone().unwrap_or_default(),
        }),
        "pose.float" => PoseNodeKind::Float(
            d.def
                .parameters
                .iter()
                .find(|p| p.kind == AnimationParameterKind::Float)
                .map(|p| p.name.clone())
                .unwrap_or_default(),
        ),
        "pose.line" => PoseNodeKind::Blend1d(vec![sample(0, 0., 0.), sample(1, 1., 0.)]),
        "pose.plane" => PoseNodeKind::Blend2d(vec![
            sample(0, 0., 0.),
            sample(1, 1., 0.),
            sample(2, 0., 1.),
        ]),
        "pose.override" => PoseNodeKind::Override {
            subtree: String::new(),
        },
        "pose.subgraph" => PoseNodeKind::Subgraph(
            d.def
                .pose_graphs
                .iter()
                .find(|g| g.name != ws.graph)
                .map(|g| g.name.clone())
                .unwrap_or_default(),
        ),
        "pose.output" => PoseNodeKind::Output,
        _ => {
            let Some(provider) = w
                .resource::<jackdaw_animation_runtime::graph::pose_extension::PoseNodeRegistry>()
                .get(kind)
            else {
                notify_error(w, "Choose a registered pose node.");
                return;
            };
            PoseNodeKind::Extension(provider.prototype.clone())
        }
    };
    graph_edit(w, "Add pose node", |g| {
        g.add(node, pos);
    });
}
fn edit_canvas(w: &mut World, root: Entity, edit: CanvasEdit) {
    if w.resource::<Workspace>().root != Some(root) {
        return;
    }
    let id = |e| {
        w.get::<PoseNodeId>(e)
            .filter(|_| w.get::<ChildOf>(e).is_some_and(|p| p.parent() == root))
            .map(|s| s.0)
    };
    match edit {
        CanvasEdit::Add(k, pos) => add_node(w, &k, pos),
        CanvasEdit::Move(m) => {
            let moves: Vec<_> = m
                .into_iter()
                .filter_map(|(e, p)| Some((id(e)?, p)))
                .collect();
            graph_edit(w, "Move pose nodes", |g| {
                for (i, p) in moves {
                    if let Some(n) = g.nodes.iter_mut().find(|n| n.id == i) {
                        n.position = p;
                    }
                }
            });
        }
        CanvasEdit::Connect(a, 0, b, port) => {
            let (Some(a), Some(b)) = (id(a), id(b)) else {
                return;
            };
            graph_edit(w, "Connect pose ports", |g| {
                let Some(src) = g.nodes.iter().find(|n| n.id == a) else {
                    return;
                };
                let Some(dst) = g.nodes.iter().find(|n| n.id == b) else {
                    return;
                };
                if let Some(&(key, t)) = dst.kind.inputs().get(port as usize)
                    && src.kind.output() == Some(t)
                {
                    let key = key.to_owned();
                    g.link(a, b, &key);
                }
            });
        }
        CanvasEdit::Connect(..) => {}
        CanvasEdit::Disconnect(es) => {
            let wires: Vec<_> = es
                .iter()
                .filter_map(|e| w.get::<Wire>(*e).map(|x| x.0.clone()))
                .collect();
            graph_edit(w, "Disconnect pose ports", |g| {
                g.links.retain(|l| !wires.contains(l))
            });
        }
        CanvasEdit::Delete(es) => {
            let ids: Vec<_> = es.into_iter().filter_map(id).collect();
            graph_edit(w, "Delete pose nodes", |g| {
                g.nodes.retain(|n| !ids.contains(&n.id));
                g.links
                    .retain(|l| !ids.contains(&l.from) && !ids.contains(&l.to));
            });
        }
    }
}
#[derive(Component)]
struct Wire(PoseLink);
fn descriptor(kind: &PoseNodeKind) -> NodeTypeDescriptor {
    let (id, title) = if let PoseNodeKind::Extension(x) = kind {
        (x.kind.as_str(), x.kind.as_str())
    } else {
        TYPES[tag(kind)]
    };
    let terminal = |label: &str, t: &str| TerminalDescriptor {
        label: label.into(),
        data_type: t.into(),
        color: if t == "pose" {
            Color::srgb(0.4, 0.8, 0.7)
        } else {
            Color::srgb(0.5, 0.7, 1.)
        },
    };
    let detail = match kind {
        PoseNodeKind::Clip(c) => &c.clip,
        PoseNodeKind::Float(n) | PoseNodeKind::Subgraph(n) => n,
        _ => "",
    };
    NodeTypeDescriptor {
        id: id.into(),
        display_name: if detail.is_empty() {
            title.into()
        } else {
            format!("{title}: {detail}")
        },
        category: "Pose".into(),
        accent_color: Color::srgb(0.3, 0.54, 0.72),
        inputs: kind.inputs().iter().map(|(k, t)| terminal(k, t)).collect(),
        outputs: kind.output().map(|t| terminal(t, t)).into_iter().collect(),
        body_components: vec![],
    }
}
fn redraw(w: &mut World, g: &PoseGraph) {
    let mut choice = selected(w).or(w.resource::<Workspace>().selection);
    let frame_initial = w.resource::<Workspace>().drawn.is_none();
    let mut view = w
        .resource::<Workspace>()
        .root
        .and_then(|e| w.get::<GraphCanvasView>(e))
        .cloned()
        .unwrap_or_default();
    if frame_initial {
        view = GraphCanvasView {
            offset: Vec2::splat(12.),
            zoom: 0.76,
        };
    }
    if let Some(old) = w.resource_mut::<Workspace>().root.take()
        && let Ok(e) = w.get_entity_mut(old)
    {
        e.despawn();
    }
    let mut palette = NodeTypeRegistry::default();
    for kind in [
        PoseNodeKind::Output,
        PoseNodeKind::Clip(default()),
        PoseNodeKind::Float(default()),
        PoseNodeKind::Blend1d(vec![]),
        PoseNodeKind::Blend2d(vec![]),
        PoseNodeKind::Override { subtree: default() },
        PoseNodeKind::Subgraph(default()),
    ] {
        palette.register(descriptor(&kind));
    }
    for r in w
        .resource::<jackdaw_animation_runtime::graph::pose_extension::PoseNodeRegistry>()
        .iter()
    {
        let mut d = descriptor(&PoseNodeKind::Extension(r.prototype.clone()));
        d.display_name = r.label.clone();
        palette.register(d);
    }
    let root = w
        .spawn((
            CanvasRoot,
            NodePalette(palette),
            NodeGraph {
                title: g.name.clone(),
            },
            view,
            GraphEditDelegate(edit_canvas),
            jackdaw_editor_core::EditorEntity,
        ))
        .id();

    let mut ids = std::collections::HashMap::new();
    for n in &g.nodes {
        let d = descriptor(&n.kind);
        let e = w
            .spawn((
                PoseNodeId(n.id),
                GraphNode {
                    node_type: d.id.clone(),
                    position: n.position,
                },
                ChildOf(root),
            ))
            .id();
        for (dir, ports) in [
            (TerminalDirection::Input, &d.inputs),
            (TerminalDirection::Output, &d.outputs),
        ] {
            for (i, p) in ports.iter().enumerate() {
                w.spawn((
                    Terminal {
                        label: p.label.clone(),
                        data_type: p.data_type.clone(),
                        direction: dir,
                        index: i as u32,
                    },
                    ChildOf(e),
                ));
            }
        }
        w.entity_mut(e).insert(InstanceDescriptor(d));
        ids.insert(n.id, e);
    }
    for l in &g.links {
        if let (Some(&src), Some(&dst), Some(idx)) = (
            ids.get(&l.from),
            ids.get(&l.to),
            g.nodes
                .iter()
                .find(|n| n.id == l.to)
                .and_then(|n| n.kind.inputs().iter().position(|(key, _)| key == &l.port)),
        ) {
            w.spawn((
                Connection {
                    source_node: src,
                    source_terminal: 0,
                    target_node: dst,
                    target_terminal: idx as u32,
                },
                Wire(l.clone()),
                ChildOf(root),
            ));
        }
    }
    if let Some(&e) = choice.and_then(|i| ids.get(&i)) {
        w.resource_mut::<GraphSelection>().entities = vec![e];
    } else {
        choice = None;
        w.resource_mut::<GraphSelection>().entities.clear();
    }
    let mut ws = w.resource_mut::<Workspace>();
    ws.root = Some(root);
    ws.drawn = Some(g.clone());
    ws.selection = choice;
    ws.properties = None;
}
#[derive(Component)]
struct Field {
    id: u32,
    key: String,
}
#[derive(Component)]
struct Applied {
    state: String,
    graph: String,
    id: u32,
}
fn show_applied(
    doc: Res<AnimationGraphDoc>,
    selection: Res<jackdaw_editor_core::selection::Selection>,
    rigs: Query<(Entity, &AnimationGraphRef)>,
    bindings: Query<(&AnimationGraphBound, &AnimationGraphPlayback)>,
    players: Query<(&AnimationPlayer, &BlendGraphHandle)>,
    mut labels: Query<(&Applied, &mut Text)>,
) {
    if labels.is_empty() {
        return;
    }
    let live = doc
        .path
        .as_deref()
        .and_then(|p| crate::graph_window::choose_preview(rigs.iter(), selection.primary(), p))
        .and_then(|e| bindings.get(e).ok());
    for (a, mut t) in &mut labels {
        let weight = live.and_then(|(b, p)| {
            let (pl, handle) = players.get(b.player).ok()?;
            if p.state != a.state || handle.0 != b.graph {
                return None;
            }
            b.pose_overlay_weight(pl, &a.state, &a.graph, a.id)
        });
        let display = weight.map_or_else(
            || "No active override".into(),
            |w| format!("Applied {w:.2}"),
        );
        if t.0 != display {
            t.0 = display;
        }
    }
}
fn source<'a>(g: &'a PoseGraph, id: u32, port: &str) -> Option<&'a PoseNodeKind> {
    let link = g.links.iter().find(|l| l.to == id && l.port == port)?;
    Some(&g.nodes.iter().find(|n| n.id == link.from)?.kind)
}
fn blend_pad(w: &mut World, host: Entity, g: &PoseGraph, n: &PoseNode) {
    let PoseNodeKind::Blend2d(ps) = &n.kind else {
        return;
    };
    let (Some(x), Some(y)) = (bezier::axis(g, n.id, "x"), bezier::axis(g, n.id, "y")) else {
        return;
    };
    let points: Vec<_> = ps
        .iter()
        .map(|s| {
            let name = match source(g, n.id, &s.port) {
                Some(PoseNodeKind::Clip(c)) => c.clip.clone(),
                Some(PoseNodeKind::Subgraph(n)) => n.clone(),
                _ => s.port.clone(),
            };
            BlendPoint2d {
                position: s.position,
                clip: AnimationClipRef {
                    clip: name,
                    ..default()
                },
            }
        })
        .collect();
    let state = w.resource::<Workspace>().state.clone();
    crate::triangle_panel::spawn_pad(
        &mut w.commands(),
        host,
        &state,
        [x, y],
        &points,
        None,
        Some((g.name.clone(), n.id)),
    );
}
fn field(w: &mut World, parent: Entity, id: u32, key: &str, value: &str) {
    w.spawn((
        Name::new(format!("Pose {id} {key}")),
        Field {
            id,
            key: key.into(),
        },
        text_edit(
            TextEditProps::default()
                .with_label(key)
                .with_default_value(value.to_owned()),
        ),
        ChildOf(parent),
    ));
}
fn change(e: On<TextEditCommitEvent>, fields: Query<&Field>, mut c: Commands) {
    let Ok(f) = fields.get(e.entity) else { return };
    let (id, key, value) = (f.id, f.key.clone(), e.text.trim().to_owned());
    c.queue(move |w: &mut World| {
        graph_edit(w, "Edit pose node", |g| {
            let Some(n) = g.nodes.iter_mut().find(|n| n.id == id) else {
                return;
            };
            match &mut n.kind {
                PoseNodeKind::Extension(x) => x.settings = value,
                PoseNodeKind::Clip(r) => {
                    if let Some(new) = parse_clip_ref(&value) {
                        *r = new;
                    }
                }
                PoseNodeKind::Override { subtree } => *subtree = value,
                PoseNodeKind::Float(name) | PoseNodeKind::Subgraph(name) => *name = value,
                PoseNodeKind::Blend1d(ps) | PoseNodeKind::Blend2d(ps) => {
                    if let Some((port, axis)) = key.rsplit_once('.')
                        && let Some(p) = ps.iter_mut().find(|p| p.port == port)
                        && let Ok(v) = value.parse::<f32>()
                        && v.is_finite()
                    {
                        if axis == "x" {
                            p.position.x = v;
                        } else {
                            p.position.y = v;
                        }
                    }
                }
                _ => {}
            }
        })
    });
}
fn action(w: &mut World, parent: Entity, label: &str, act: &str, arg: Option<(&str, &str)>) {
    let mut op = ButtonOperatorCall::new(PoseEditOp::ID).with_param("action", act.to_owned());
    if let Some((k, v)) = arg {
        op = op.with_param(k.to_owned(), v.to_owned());
    }
    w.spawn((
        button(ButtonProps::new(label.to_owned()).with_size(ButtonSize::MD)),
        op,
        ChildOf(parent),
    ));
}
pub(super) fn sync(w: &mut World) {
    // Adding Children moves an inspector to another archetype. Keep a stable
    // host when two graph views coexist so a drag survives the next update.
    let Some(host) = w.query_filtered::<Entity, With<Inspector>>().iter(w).min() else {
        if w.resource::<LivePreview>().active.is_some() {
            return_preview(w);
        }
        if !w.resource::<Workspace>().graph.is_empty() {
            close(w);
        }
        return;
    };
    let changed = w.resource::<LivePreview>().checked.as_ref()
        != Some(&w.resource::<AnimationGraphDoc>().def);
    if changed {
        let def = w.resource::<AnimationGraphDoc>().def.clone();
        let diagnostic = def
            .validate_pose_graphs()
            .and_then(|_| def.validate_pose_providers(w.resource()))
            .err()
            .unwrap_or_default();
        let mut live = w.resource_mut::<LivePreview>();
        live.checked = Some(def);
        live.diagnostic = diagnostic;
        w.resource_mut::<Workspace>().properties = None;
    }
    sync_preview(w, changed);
    let ws = w.resource::<Workspace>();
    if ws.graph.is_empty() {
        return;
    }
    let d = w.resource::<AnimationGraphDoc>();
    let Some(g) = d
        .def
        .pose_graphs
        .iter()
        .find(|g| g.name == ws.graph && d.path.as_ref() == Some(&ws.path))
    else {
        close(w);
        return;
    };
    let redraw_graph = (ws.drawn.as_ref() != Some(g)).then(|| g.clone());
    if let Some(g) = redraw_graph {
        redraw(w, &g);
    }
    let chosen = selected(w);
    let key = (chosen, host);
    if w.resource::<Workspace>().properties == Some(key) {
        return;
    }
    let ws = w.resource::<Workspace>();
    let g = ws.drawn.as_ref().unwrap().clone();
    let diagnostic = w.resource::<LivePreview>().diagnostic.clone();
    if let Some(kids) = w.get::<Children>(host) {
        for e in kids.iter().collect::<Vec<_>>() {
            w.entity_mut(e).despawn();
        }
    }
    action(w, host, "State machine", "back", None);
    action(w, host, "Fit", "fit", None);
    w.spawn((
        Text::new(format!("{} / {}", w.resource::<Workspace>().state, g.name)),
        TextFont {
            font_size: jackdaw_feathers::tokens::TEXT_SIZE_SM,
            ..default()
        },
        ChildOf(host),
    ));
    w.spawn((
        Text::new("Right-click to add"),
        TextFont {
            font_size: jackdaw_feathers::tokens::TEXT_SIZE_SM,
            ..default()
        },
        ChildOf(host),
    ));
    let state = w.resource::<Workspace>().state.clone();
    if w.resource::<AnimationGraphDoc>()
        .state(&state)
        .is_some_and(|s| !matches!(&s.motion,AnimationMotion::PoseGraph(name) if name==&g.name))
    {
        w.spawn((
            button(ButtonProps::new("Use for state").with_size(ButtonSize::MD)),
            ButtonOperatorCall::new(PoseEditOp::ID)
                .with_param("action", "assign")
                .with_param("state", state)
                .with_param("graph", g.name.clone()),
            ChildOf(host),
        ));
    }
    action(w, host, "New subgraph", "new", None);
    action(w, host, "Copy", "copy", None);
    action(w, host, "Paste", "paste", None);
    for name in w
        .resource::<AnimationGraphDoc>()
        .def
        .pose_graphs
        .iter()
        .map(|g| g.name.clone())
        .collect::<Vec<_>>()
    {
        if name != g.name {
            action(w, host, &name, "open", Some(("graph", &name)));
        }
    }
    if let Some(n) = chosen.and_then(|i| g.nodes.iter().find(|n| n.id == i)) {
        match &n.kind {
            PoseNodeKind::Extension(x) if x.kind == crate::pose_curve::KIND => {
                bezier::inspect(w, host, &g, n.id, x);
            }
            PoseNodeKind::Extension(x) => field(w, host, n.id, "Settings", &x.settings),
            PoseNodeKind::Clip(c) => {
                field(w, host, n.id, "Clip", &format!("{}#{}", c.source, c.clip))
            }
            PoseNodeKind::Float(v) => {
                field(w, host, n.id, "Parameter", v);
                if g.links.iter().any(|link| link.from == n.id) {
                    bezier::runtime_note(w, host);
                    action(w, host, "Add Bezier", "bezier", None);
                }
            }
            PoseNodeKind::Subgraph(v) => field(w, host, n.id, "Graph", v),
            PoseNodeKind::Override { subtree } => {
                field(w, host, n.id, "Bone subtree", subtree);
                let state = w.resource::<Workspace>().state.clone();
                w.spawn((
                    Text::new(""),
                    Applied {
                        state,
                        graph: g.name.clone(),
                        id: n.id,
                    },
                    ChildOf(host),
                ));
            }
            PoseNodeKind::Blend1d(ps) | PoseNodeKind::Blend2d(ps) => {
                blend_pad(w, host, &g, n);
                action(w, host, "Add sample", "sample", None);
                for p in ps {
                    action(
                        w,
                        host,
                        &format!("Remove {}", p.port),
                        "remove_sample",
                        Some(("kind", &p.port)),
                    );
                    field(
                        w,
                        host,
                        n.id,
                        &format!("{}.x", p.port),
                        &p.position.x.to_string(),
                    );
                    if matches!(n.kind, PoseNodeKind::Blend2d(_)) {
                        field(
                            w,
                            host,
                            n.id,
                            &format!("{}.y", p.port),
                            &p.position.y.to_string(),
                        );
                    }
                }
            }
            _ => {}
        }
    }
    if !diagnostic.is_empty() {
        w.spawn((Text::new(diagnostic), ChildOf(host)));
    }
    let mut ws = w.resource_mut::<Workspace>();
    ws.selection = chosen;
    ws.properties = Some(key);
}
pub(super) fn plugin(app: &mut App) {
    bezier::install(app);
    app.init_resource::<Workspace>()
        .init_resource::<LivePreview>()
        .init_resource::<Clipboard>()
        .add_observer(change)
        .add_observer(double_click)
        .add_systems(Update, fit_canvas)
        .add_systems(
            Update,
            show_applied.after(jackdaw_animation_runtime::AnimationSetSystems),
        );
}
