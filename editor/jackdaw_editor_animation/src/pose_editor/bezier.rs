//! Reuse the timeline handles on a graph-owned float response curve.
use super::*;
use crate::pose_curve::{INPUT, KIND, PoseCurve};
use bevy::animation::AnimationTargetId;
use jackdaw_animation::bezier::BezierEdited;
use jackdaw_animation_runtime::graph::pose_extension::*;

impl PoseKernel for PoseCurve {
    fn evaluate(
        &mut self,
        _: &[(AnimationTargetId, TrsChannel)],
        inputs: &[PoseInput],
        _: f32,
        output: PoseOutput,
    ) {
        if let ([PoseInput::Float(value)], PoseOutput::Float(result)) = (inputs, output) {
            *result = self.sample(*value);
        }
    }
}

fn descriptor(settings: String) -> ExtensionNode {
    ExtensionNode {
        kind: KIND.into(),
        inputs: vec![PosePort {
            key: INPUT.into(),
            ty: PoseType::Float,
        }],
        output: PoseType::Float,
        settings,
    }
}

pub(super) fn install(app: &mut App) {
    let mut nodes = app.world_mut().get_resource_or_init::<PoseNodeRegistry>();
    // A host can register its own evaluator before installing the editor.
    if nodes.get(KIND).is_none() {
        nodes
            .register(PoseRegistration {
                label: "Bezier response".into(),
                prototype: descriptor("[[0.42,0,0.58,1],[0,1]]".into()),
                compile: |s| Ok(Box::new(PoseCurve::parse(s)?)),
            })
            .expect("valid built-in Bezier pose operator");
    }
    app.add_systems(Update, commit);
}

// Select the inserted curve on the next canvas rebuild.
fn focus(w: &mut World, id: u32) {
    w.resource_mut::<GraphSelection>().entities.clear();
    w.resource_mut::<Workspace>().selection = Some(id);
}

pub(super) fn insert(w: &mut World) {
    let Some(id) = selected(w) else { return };
    let mut added = None;
    graph_edit(w, "Add Bezier response", |g| {
        let Some(node) = g
            .nodes
            .iter()
            .find(|n| n.id == id && matches!(n.kind, PoseNodeKind::Float(_)))
        else {
            return;
        };
        let pos = node.position;
        let mut knots = Vec::new();
        let mut connected = false;
        for link in g.links.iter().filter(|l| l.from == id) {
            connected = true;
            let Some(target) = g.nodes.iter().find(|n| n.id == link.to) else {
                return;
            };
            match &target.kind {
                PoseNodeKind::Blend1d(samples) => {
                    knots.extend(samples.iter().map(|s| s.position.x))
                }
                PoseNodeKind::Blend2d(samples) => knots.extend(samples.iter().map(|s| {
                    if link.port == "x" {
                        s.position.x
                    } else {
                        s.position.y
                    }
                })),
                _ => knots.extend([0., 1.]),
            }
        }
        if !connected {
            return;
        }
        knots.sort_by(f32::total_cmp);
        knots.dedup();
        if knots.len() < 2 {
            knots = vec![0., 1.];
        }
        // Start with the identity so inserting the node cannot change playback.
        let Ok(settings) = serde_json::to_string(&([0.25, 0.25, 0.75, 0.75], knots)) else {
            return;
        };
        let next = g.add(
            PoseNodeKind::Extension(descriptor(settings)),
            pos + Vec2::new(175., -75.),
        );
        for link in g.links.iter_mut().filter(|l| l.from == id) {
            link.from = next;
        }
        g.link(id, next, INPUT);
        added = Some(next);
    });
    if let Some(next) = added {
        focus(w, next);
    }
}

pub(super) fn remove(w: &mut World) {
    let Some(id) = selected(w) else { return };
    let mut upstream = None;
    graph_edit(w, "Remove Bezier response", |g| {
        if !g
            .nodes
            .iter()
            .any(|n| n.id == id && matches!(&n.kind, PoseNodeKind::Extension(x) if x.kind == KIND))
        {
            return;
        }
        upstream = g
            .links
            .iter()
            .find(|l| l.to == id && l.port == INPUT)
            .map(|l| l.from);
        g.nodes.retain(|n| n.id != id);
        g.links
            .retain(|l| l.to != id && (l.from != id || upstream.is_some()));
        if let Some(source) = upstream {
            for link in g.links.iter_mut().filter(|l| l.from == id) {
                link.from = source;
            }
        }
    });
    if let Some(source) = upstream {
        focus(w, source);
    }
}

#[derive(Component)]
struct Target {
    document: Entity,
    graph: String,
    node: u32,
    original: String,
}

pub(super) fn runtime_note(w: &mut World, host: Entity) {
    w.spawn((
        Text::new(format!("Game playback requires the {KIND} pose provider.")),
        TextFont {
            font_size: jackdaw_feathers::tokens::TEXT_SIZE_SM,
            ..default()
        },
        ChildOf(host),
    ));
}

pub(super) fn inspect(
    w: &mut World,
    host: Entity,
    graph: &PoseGraph,
    node: u32,
    spec: &ExtensionNode,
) {
    runtime_note(w, host);
    action(w, host, "Remove Bezier", "remove_bezier", None);
    let Some(document) = w.resource::<AnimationGraphDoc>().graph else {
        return;
    };
    let Ok(curve) = PoseCurve::parse(&spec.settings) else {
        field(w, host, node, "Settings", &spec.settings);
        return;
    };
    let plot = w
        .spawn((
            Target {
                document,
                graph: graph.name.clone(),
                node,
                original: spec.settings.clone(),
            },
            Node {
                width: Val::Px(jackdaw_animation::sheet::TRACK_COLUMN_WIDTH),
                flex_shrink: 0.,
                ..default()
            },
            ChildOf(host),
        ))
        .id();
    jackdaw_animation::spawn_bezier_editor(&mut w.commands(), plot, plot, curve.handles);
}

fn commit(mut edits: MessageReader<BezierEdited>, mut commands: Commands) {
    for &edit in edits.read() {
        commands.queue(move |w: &mut World| {
            let Some(target) = w.get::<Target>(edit.track) else {
                return;
            };
            if w.resource::<AnimationGraphDoc>().graph != Some(target.document)
                || w.resource::<Workspace>().graph != target.graph
                || !edit.after.is_finite()
                || edit.before == edit.after
            {
                return;
            }
            let (id, original) = (target.node, target.original.clone());
            let Ok(curve) = PoseCurve::parse(&original) else {
                return;
            };
            if curve.handles != edit.before {
                return;
            }
            let Ok(settings) = serde_json::to_string(&(
                edit.after.clamp(Vec4::ZERO, Vec4::ONE).to_array(),
                curve.knots,
            )) else {
                return;
            };
            graph_edit(w, "Edit Bezier response", |g| {
                if let Some(n) = g.nodes.iter_mut().find(|n| n.id == id)
                    && let PoseNodeKind::Extension(spec) = &mut n.kind
                    && spec.kind == KIND
                    && spec.settings == original
                {
                    spec.settings = settings;
                }
            });
        });
    }
}

// Follow only known, invertible scalar nodes. A graph under edit can be cyclic.
pub(super) fn axis<'a>(
    g: &'a PoseGraph,
    mut id: u32,
    mut port: &str,
) -> Option<(&'a String, Vec<PoseCurve>)> {
    let mut curves = Vec::new();
    for _ in 0..g.nodes.len() {
        let link = g.links.iter().find(|l| l.to == id && l.port == port)?;
        id = link.from;
        match &g.nodes.iter().find(|n| n.id == id)?.kind {
            PoseNodeKind::Float(name) => {
                curves.reverse();
                return Some((name, curves));
            }
            PoseNodeKind::Extension(node) if node.kind == KIND => {
                curves.push(PoseCurve::parse(&node.settings).ok()?);
                port = INPUT;
            }
            _ => return None,
        }
    }
    None
}

#[test]
fn installing_the_editor_preserves_the_hosts_bezier_provider() {
    let mut app = App::new();
    app.init_resource::<PoseNodeRegistry>();
    app.world_mut()
        .resource_mut::<PoseNodeRegistry>()
        .register(PoseRegistration {
            label: "Host response".into(),
            prototype: descriptor("[[0,0,1,1],[0,1]]".into()),
            compile: |s| Ok(Box::new(PoseCurve::parse(s)?)),
        })
        .unwrap();
    install(&mut app);
    let registry = app.world().resource::<PoseNodeRegistry>();
    assert_eq!(registry.get(KIND).unwrap().label, "Host response");
}

#[test]
fn blend_pad_resolves_both_axes_through_curves_and_rejects_cycles() {
    let mut g = PoseGraph::default();
    let x = g.add(PoseNodeKind::Float("x_speed".into()), Vec2::ZERO);
    let y = g.add(PoseNodeKind::Float("y_speed".into()), Vec2::ZERO);
    let samples = [Vec2::ZERO, Vec2::X, Vec2::Y]
        .into_iter()
        .enumerate()
        .map(|(i, position)| PoseSample {
            position,
            port: format!("p{i}"),
            ..default()
        })
        .collect();
    let pad = g.add(PoseNodeKind::Blend2d(samples), Vec2::ZERO);
    let a = g.add(
        PoseNodeKind::Extension(descriptor("[[0,0,0,1],[0,1]]".into())),
        Vec2::ZERO,
    );
    let b = g.add(
        PoseNodeKind::Extension(descriptor("[[0,1,1,1],[0,1]]".into())),
        Vec2::ZERO,
    );
    g.link(x, a, INPUT);
    g.link(a, b, INPUT);
    g.link(b, pad, "x");
    g.link(y, pad, "y");
    let mut world = World::new();
    world.init_resource::<Workspace>();
    let host = world.spawn_empty().id();
    blend_pad(
        &mut world,
        host,
        &g,
        g.nodes.iter().find(|n| n.id == pad).unwrap(),
    );
    world.flush();
    assert!(
        world
            .query::<&Name>()
            .iter(&world)
            .any(|name| name.as_str() == "2D blend field")
    );
    let (name, curves) = axis(&g, pad, "x").unwrap();
    assert_eq!(name, "x_speed");
    let response = crate::triangle_panel::Response::new(curves);
    let v = response.display(0.125);
    assert!((v - 0.875).abs() < 1e-5);
    assert!((response.input(v) - 0.125).abs() < 1e-5);
    assert!((response.display(0.5) - 0.5).abs() > 0.01);
    assert!((response.input(response.display(0.5)) - 0.5).abs() < 1e-4);
    assert_eq!(axis(&g, pad, "y").unwrap().0, "y_speed");
    g.link(b, a, INPUT);
    assert!(axis(&g, pad, "x").is_none());
}
