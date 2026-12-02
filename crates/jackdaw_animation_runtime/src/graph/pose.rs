//! Versioned, entity-independent pose graph authoring data. Connections name
//! input ports; sample port IDs survive sample reordering and canvas moves.
use super::*;
use std::collections::BTreeMap;

#[derive(Reflect, Serialize, Deserialize, Clone, Debug, PartialEq)]
#[reflect(Default)]
/// A reusable pose graph in an animation graph asset.
pub struct PoseGraph {
    /// Format version (currently one).
    pub version: u32,
    /// Unique asset-local graph name.
    pub name: String,
    /// Authored nodes, including one output.
    pub nodes: Vec<PoseNode>,
    /// Directed connections to named inputs.
    pub links: Vec<PoseLink>,
}
impl Default for PoseGraph {
    fn default() -> Self {
        Self {
            version: 1,
            name: String::new(),
            nodes: vec![],
            links: vec![],
        }
    }
}
#[derive(Reflect, Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
#[reflect(Default)]
/// A persistent node independent of the editor ECS world.
pub struct PoseNode {
    /// Unique identity within this graph.
    pub id: u32,
    /// Canvas position, or the coordinates of a blend sample.
    pub position: Vec2,
    /// Operation and its authored settings.
    pub kind: PoseNodeKind,
}
#[derive(Reflect, Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
#[reflect(Default)]
/// Supported pose and float operations.
pub enum PoseNodeKind {
    #[default]
    /// Final pose sink.
    Output,
    /// Sample a named animation clip.
    Clip(AnimationClipRef),
    /// Read a float from the playing rig.
    Float(String),
    /// Mix pose inputs along one axis.
    Blend1d(Vec<PoseSample>),
    /// Mix pose inputs on a triangulated plane.
    Blend2d(Vec<PoseSample>),
    /// Override a subtree with the second pose.
    Override {
        /// Named path below the skeleton root.
        subtree: String,
    },
    /// Use another graph in the same library.
    Subgraph(String),
    /// Rust operator supplied by a registered plugin.
    Extension(pose_extension::ExtensionNode),
}
#[derive(Reflect, Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[reflect(Default)]
/// A weighted input on a blend node.
pub struct PoseSample {
    /// Optional authored gait contacts for 1D locomotion.
    pub contacts: Option<GaitContacts>,
    /// Distance travelled per stride.
    pub stride_metres: f32,
    /// Persistent input port key.
    pub port: String,
    /// Canvas position, or the coordinates of a blend sample.
    pub position: Vec2,
}
#[derive(Reflect, Serialize, Deserialize, Default, Clone, Debug, PartialEq, Eq)]
#[reflect(Default)]
/// One typed connection between two nodes.
pub struct PoseLink {
    /// Source node, supplying its single output.
    pub from: u32,
    /// Destination node.
    pub to: u32,
    /// Persistent input port key.
    pub port: String,
}

impl PoseNodeKind {
    /// Declared inputs in evaluation order, with their type keys.
    pub fn inputs(&self) -> Vec<(&str, &'static str)> {
        match self {
            Self::Extension(n) => n
                .inputs
                .iter()
                .map(|p| (p.key.as_str(), p.ty.key()))
                .collect(),
            Self::Output => vec![("pose", "pose")],
            Self::Clip(_) | Self::Float(_) | Self::Subgraph(_) => vec![],
            Self::Override { .. } => {
                vec![("base", "pose"), ("overlay", "pose"), ("weight", "float")]
            }
            Self::Blend1d(points) | Self::Blend2d(points) => {
                let mut inputs = if matches!(self, Self::Blend1d(_)) {
                    vec![("axis", "float")]
                } else {
                    vec![("x", "float"), ("y", "float")]
                };
                inputs.extend(points.iter().map(|p| (p.port.as_str(), "pose")));
                inputs
            }
        }
    }
    /// Type of the output port, if present.
    pub fn output(&self) -> Option<&'static str> {
        match self {
            Self::Extension(n) => Some(n.output.key()),
            Self::Output => None,
            Self::Float(_) => Some("float"),
            _ => Some("pose"),
        }
    }
}

/// A dependency-ordered list shared by fan-out consumers. Names plus node
/// IDs scope otherwise identical node numbers in different subgraphs.
pub struct PosePlan<'a> {
    /// Reachable nodes in dependency order.
    pub order: Vec<(&'a str, &'a PoseNode)>,
    /// Input indices into the evaluation order for each node.
    pub inputs: Vec<Vec<usize>>,
}
impl<'a> PosePlan<'a> {
    /// Resolve links and subgraph references and diagnose invalid dependencies.
    pub fn compile(graphs: &'a [PoseGraph], entry: &str) -> Result<Self, String> {
        Self::build(graphs, entry, false)
    }
    fn build(
        graphs: &'a [PoseGraph],
        entry: &str,
        validate_detached: bool,
    ) -> Result<Self, String> {
        let mut by_name = BTreeMap::new();
        for graph in graphs {
            if graph.name.is_empty() || by_name.insert(graph.name.as_str(), graph).is_some() {
                return Err(format!(
                    "Duplicate or empty pose graph name: {}",
                    graph.name
                ));
            }
        }
        let mut c = Compiler {
            by_name,
            visited: HashMap::new(),
            visiting: HashSet::new(),
            plan: Self {
                order: vec![],
                inputs: vec![],
            },
        };
        c.graph(entry)?;
        if validate_detached {
            let g = c.by_name[entry];
            for n in &g.nodes {
                c.node(g, n)?;
            }
        }
        Ok(c.plan)
    }
}
struct Compiler<'a> {
    by_name: BTreeMap<&'a str, &'a PoseGraph>,
    visited: HashMap<(&'a str, u32), usize>,
    visiting: HashSet<(&'a str, u32)>,
    plan: PosePlan<'a>,
}
impl<'a> Compiler<'a> {
    fn graph(&mut self, name: &str) -> Result<usize, String> {
        let g = *self
            .by_name
            .get(name)
            .ok_or_else(|| format!("Unknown pose graph {name}"))?;
        if g.version != 1 {
            return Err(format!(
                "{name}: unsupported pose graph version {}",
                g.version
            ));
        }
        let mut ids = HashSet::new();
        for n in &g.nodes {
            if !ids.insert(n.id) {
                return Err(format!("{name}: duplicate node {}", n.id));
            }
        }
        let mut outputs = g
            .nodes
            .iter()
            .filter(|n| matches!(n.kind, PoseNodeKind::Output));
        let output = outputs
            .next()
            .ok_or_else(|| format!("{name}: missing Output"))?;
        if outputs.next().is_some() {
            return Err(format!("{name}: multiple Outputs"));
        }
        let mut connected = HashSet::new();
        for l in &g.links {
            let src = g
                .nodes
                .iter()
                .find(|n| n.id == l.from)
                .ok_or_else(|| format!("{name}: missing source {}", l.from))?;
            let dst = g
                .nodes
                .iter()
                .find(|n| n.id == l.to)
                .ok_or_else(|| format!("{name}: missing destination {}", l.to))?;
            let target = dst.kind.inputs().into_iter().find(|(p, _)| *p == l.port);
            if target.is_none()
                || target.map(|(_, t)| t) != src.kind.output()
                || !connected.insert((l.to, &l.port))
            {
                return Err(format!(
                    "{name}: invalid connection {} -> {}.{}",
                    l.from, l.to, l.port
                ));
            }
        }
        self.node(g, output)
    }
    fn node(&mut self, g: &'a PoseGraph, n: &'a PoseNode) -> Result<usize, String> {
        let key = (g.name.as_str(), n.id);
        if let Some(&i) = self.visited.get(&key) {
            return Ok(i);
        }
        if !self.visiting.insert(key) {
            return Err(format!("Cycle at {} node {}", g.name, n.id));
        }
        let mut inputs = vec![];
        let mut seen = HashSet::new();
        for (port, _) in n.kind.inputs() {
            if port.is_empty() || !seen.insert(port) {
                return Err(format!("{} node {}: invalid port {port}", g.name, n.id));
            }
            let link = g
                .links
                .iter()
                .find(|l| l.to == n.id && l.port == port)
                .ok_or_else(|| format!("{} node {}: connect {port}", g.name, n.id))?;
            let source = g.nodes.iter().find(|q| q.id == link.from).unwrap();
            inputs.push(self.node(g, source)?);
        }
        if let PoseNodeKind::Subgraph(name) = &n.kind {
            inputs.push(self.graph(name)?);
        }
        let i = self.plan.order.len();
        self.plan.order.push((key.0, n));
        self.plan.inputs.push(inputs);
        self.visited.insert(key, i);
        self.visiting.remove(&key);
        Ok(i)
    }
}

impl PoseGraph {
    /// Expand an existing state into editable nodes without changing the source state.
    pub fn from_state(state: &AnimationGraphState, name: String) -> Self {
        let mut g = Self { name, ..default() };
        let clip = |c: &AnimationClipRef| PoseNodeKind::Clip(c.clone());
        let base = match &state.motion {
            AnimationMotion::Clip(c) | AnimationMotion::SubtreeOverride { base: c, .. } => {
                g.add(clip(c), Vec2::ZERO)
            }
            AnimationMotion::PoseGraph(s) => g.add(PoseNodeKind::Subgraph(s.clone()), Vec2::ZERO),
            motion => {
                let (mut points, mut sources, mut axes) = (vec![], vec![], vec![]);
                match motion {
                    AnimationMotion::Blend1d {
                        parameter,
                        points: ps,
                    } => {
                        axes.push(("axis", parameter));
                        let mut sorted: Vec<_> = ps.iter().collect();
                        sorted.sort_by(|a, b| a.threshold.total_cmp(&b.threshold));
                        for (i, p) in sorted.into_iter().enumerate() {
                            points.push(PoseSample {
                                port: format!("sample{i}"),
                                position: Vec2::new(p.threshold, 0.),
                                stride_metres: p.stride_metres,
                                contacts: p.contacts,
                            });
                            sources.push(&p.clip);
                        }
                    }
                    AnimationMotion::Blend2d {
                        x_parameter,
                        y_parameter,
                        points: ps,
                    } => {
                        axes.extend([("x", x_parameter), ("y", y_parameter)]);
                        for (i, p) in ps.iter().enumerate() {
                            points.push(PoseSample {
                                port: format!("sample{i}"),
                                position: p.position,
                                ..default()
                            });
                            sources.push(&p.clip);
                        }
                    }
                    _ => unreachable!(),
                }
                let mut wires = vec![];
                for (i, c) in sources.into_iter().enumerate() {
                    wires.push((
                        points[i].port.clone(),
                        g.add(clip(c), Vec2::new(0., i as f32 * 90.)),
                    ));
                }
                for (port, parameter) in axes {
                    wires.push((
                        port.into(),
                        g.add(
                            PoseNodeKind::Float(parameter.clone()),
                            Vec2::new(0., wires.len() as f32 * 90.),
                        ),
                    ));
                }
                let kind = if matches!(motion, AnimationMotion::Blend1d { .. }) {
                    PoseNodeKind::Blend1d(points)
                } else {
                    PoseNodeKind::Blend2d(points)
                };
                let id = g.add(kind, Vec2::new(240., 90.));
                for (port, from) in wires {
                    g.link(from, id, &port);
                }
                id
            }
        };
        let pose = if let Some((c, path, w)) = state.overlay_settings() {
            let over = g.add(clip(c), Vec2::new(240., 300.));
            let weight = g.add(PoseNodeKind::Float(w.into()), Vec2::new(240., 400.));
            let layer = g.add(
                PoseNodeKind::Override {
                    subtree: path.into(),
                },
                Vec2::new(490., 100.),
            );
            g.link(base, layer, "base");
            g.link(over, layer, "overlay");
            g.link(weight, layer, "weight");
            layer
        } else {
            base
        };
        let out = g.add(PoseNodeKind::Output, Vec2::new(740., 100.));
        g.link(pose, out, "pose");
        g
    }
    /// Append a node with an unused ID and return it.
    pub fn add(&mut self, kind: PoseNodeKind, position: Vec2) -> u32 {
        let id = (1..=u32::MAX)
            .find(|id| self.nodes.iter().all(|n| n.id != *id))
            .expect("node IDs exhausted");
        self.nodes.push(PoseNode { id, kind, position });
        id
    }
    /// Replace the incoming link to a single input port.
    pub fn link(&mut self, from: u32, to: u32, port: &str) {
        self.links.retain(|l| l.to != to || l.port != port);
        self.links.push(PoseLink {
            from,
            to,
            port: port.into(),
        });
    }
}

impl AnimationGraphDef {
    /// Check all stored graphs before replacing a previously playable asset.
    pub fn validate_pose_graphs(&self) -> Result<(), String> {
        for g in &self.pose_graphs {
            let plan = PosePlan::build(&self.pose_graphs, &g.name, true)?;
            for (name, n) in plan.order {
                let reason = match &n.kind {
                    PoseNodeKind::Clip(c) if c.source.is_empty() || c.clip.is_empty() => {
                        Some("select a clip")
                    }
                    PoseNodeKind::Float(key)
                        if !self
                            .parameters
                            .iter()
                            .any(|p| p.name == *key && p.kind == AnimationParameterKind::Float) =>
                    {
                        Some("select a declared float")
                    }
                    PoseNodeKind::Blend1d(p)
                        if p.is_empty()
                            || p.iter().any(|p| !p.position.x.is_finite())
                            || p.windows(2).any(|w| w[0].position.x >= w[1].position.x) =>
                    {
                        Some("1D thresholds must increase")
                    }
                    PoseNodeKind::Blend2d(p) => BlendSpace2d::from_positions(
                        &p.iter().map(|s| s.position).collect::<Vec<_>>(),
                    )
                    .err(),
                    PoseNodeKind::Override { subtree } if subtree.split('/').any(str::is_empty) => {
                        Some("select a bone subtree")
                    }
                    _ => None,
                };
                if let Some(reason) = reason {
                    return Err(format!("{name}, node {}: {reason}", n.id));
                }
            }
        }
        for s in &self.states {
            if let AnimationMotion::PoseGraph(name) = &s.motion
                && !self.pose_graphs.iter().any(|g| g.name == *name)
            {
                return Err(format!("State {} references missing graph {name}", s.name));
            }
        }
        Ok(())
    }
}

// Preserve the existing solver for the exact clip/locomotion/layer topologies
// it implements, including contact clocks, sparse masks and hot-reload fades.
pub(super) fn native_state(
    state: &AnimationGraphState,
    graphs: &[PoseGraph],
) -> Option<AnimationGraphState> {
    let AnimationMotion::PoseGraph(name) = &state.motion else {
        return None;
    };
    let plan = PosePlan::compile(graphs, name).ok()?;
    let mut consumers = HashSet::new();
    if plan.inputs.iter().flatten().any(|i| !consumers.insert(*i)) {
        return None;
    }
    let resolve = |mut i: usize| {
        while matches!(
            plan.order[i].1.kind,
            PoseNodeKind::Output | PoseNodeKind::Subgraph(_)
        ) {
            i = plan.inputs[i][0];
        }
        i
    };
    let clip = |i| match &plan.order[resolve(i)].1.kind {
        PoseNodeKind::Clip(c) => Some(c.clone()),
        _ => None,
    };
    let float = |i| match &plan.order[resolve(i)].1.kind {
        PoseNodeKind::Float(s) => Some(s.clone()),
        _ => None,
    };
    let mut i = resolve(plan.order.len() - 1);
    let mut result = state.clone();
    result.blend_overlay = None;
    let layer = if let PoseNodeKind::Override { subtree } = &plan.order[i].1.kind {
        let ports = &plan.inputs[i];
        i = resolve(ports[0]);
        Some(BlendOverlay {
            clip: clip(ports[1])?,
            weight_parameter: float(ports[2])?,
            subtree: subtree.clone(),
        })
    } else {
        None
    };
    let ports = &plan.inputs[i];
    result.motion = match &plan.order[i].1.kind {
        PoseNodeKind::Clip(c) => {
            if let Some(l) = layer {
                return Some(AnimationGraphState {
                    motion: AnimationMotion::SubtreeOverride {
                        base: c.clone(),
                        overlay: l.clip,
                        subtree: l.subtree,
                        weight_parameter: l.weight_parameter,
                    },
                    ..result
                });
            }
            AnimationMotion::Clip(c.clone())
        }
        PoseNodeKind::Blend1d(ps) => AnimationMotion::Blend1d {
            parameter: float(ports[0])?,
            points: ps
                .iter()
                .zip(&ports[1..])
                .map(|(p, &k)| {
                    Some(AnimationBlendPoint {
                        threshold: p.position.x,
                        clip: clip(k)?,
                        contacts: p.contacts,
                        stride_metres: p.stride_metres,
                    })
                })
                .collect::<Option<_>>()?,
        },
        PoseNodeKind::Blend2d(ps) => AnimationMotion::Blend2d {
            x_parameter: float(ports[0])?,
            y_parameter: float(ports[1])?,
            points: ps
                .iter()
                .zip(&ports[2..])
                .map(|(p, &k)| {
                    Some(BlendPoint2d {
                        position: p.position,
                        clip: clip(k)?,
                    })
                })
                .collect::<Option<_>>()?,
        },
        _ => return None,
    };
    result.blend_overlay = layer;
    Some(result)
}

impl AnimationGraphDef {
    /// Compare executable content while ignoring editor-only graph positions.
    pub fn same_playback_as(&self, other: &Self) -> bool {
        if self == other {
            return true;
        }
        let mut normalized = self.clone();
        for (state, other_state) in normalized.states.iter_mut().zip(&other.states) {
            state.position = other_state.position;
        }
        for (graph, other_graph) in normalized.pose_graphs.iter_mut().zip(&other.pose_graphs) {
            for (n, m) in graph.nodes.iter_mut().zip(&other_graph.nodes) {
                n.position = m.position;
            }
        }
        normalized == *other
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn reference(name: &str, target: &str) -> PoseGraph {
        let mut g = PoseGraph {
            name: name.into(),
            ..default()
        };
        let s = g.add(PoseNodeKind::Subgraph(target.into()), Vec2::ZERO);
        let o = g.add(PoseNodeKind::Output, Vec2::X);
        g.link(s, o, "pose");
        g
    }
    #[test]
    fn a_cycle_between_assets_local_subgraphs_reports_the_node() {
        let gs = [reference("A", "B"), reference("B", "A")];
        let msg = PosePlan::compile(&gs, "A").err().unwrap();
        assert!(msg.contains("Cycle at A node"));
    }
    #[test]
    fn an_input_type_mismatch_names_the_destination() {
        let mut g = reference("A", "unused");
        g.nodes[0].kind = PoseNodeKind::Float("weight".into());
        let msg = PosePlan::compile(&[g], "A").err().unwrap();
        assert!(msg.contains("2.pose"));
    }
    #[test]
    fn changing_only_layout_does_not_invalidate_live_playback() {
        let mut a = AnimationGraphDef::default();
        a.pose_graphs.push(reference("A", "B"));
        let mut b = a.clone();
        b.pose_graphs[0].nodes[0].position = Vec2::new(60., 90.);
        assert!(a.same_playback_as(&b));
        b.pose_graphs[0].links.clear();
        assert!(!a.same_playback_as(&b));
    }
}
