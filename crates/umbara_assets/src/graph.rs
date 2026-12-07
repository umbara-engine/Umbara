//! Shader graphs (`.ushadergraph`): shaders made of nodes joined by links, for those who'd
//! rather not write WGSL. A graph generates the text of a `.ushader` ([`ShaderGraph::to_shader`])
//! and from there it's a shader like any other: materials use it, the renderer checks it,
//! builds carry it.
//!
//! Every link carries a `vec4<f32>`; nodes that make one number make it in all four
//! components (so a number can go into a colour's input and tint it), and inputs that take one
//! read the first. A link from an output to an input: an input takes one link, an output feeds
//! any number. An input with no link uses the node's own value for it (edited on the node).

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::material::SurfaceMode;

/// What a graph makes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum GraphStage {
    #[default]
    Surface,
    Post,
}

/// What a property node declares (and shows in its materials).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum PropKind {
    Float,
    Range(f32, f32),
    Color,
    HdrColor,
    Vector,
    /// A texture, white, black, gray or a flat normal map where the material sets none.
    Texture(TexDefault),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TexDefault {
    #[default]
    White,
    Black,
    Gray,
    Normal,
}

/// How a Compare node compares its two inputs (component by component: 1 where it holds).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CompareOp {
    #[default]
    Greater,
    GreaterOrEqual,
    Less,
    LessOrEqual,
    Equal,
    NotEqual,
}

impl CompareOp {
    pub const ALL: [CompareOp; 6] = [
        CompareOp::Greater,
        CompareOp::GreaterOrEqual,
        CompareOp::Less,
        CompareOp::LessOrEqual,
        CompareOp::Equal,
        CompareOp::NotEqual,
    ];

    pub fn symbol(self) -> &'static str {
        match self {
            CompareOp::Greater => ">",
            CompareOp::GreaterOrEqual => ">=",
            CompareOp::Less => "<",
            CompareOp::LessOrEqual => "<=",
            CompareOp::Equal => "==",
            CompareOp::NotEqual => "!=",
        }
    }
}

/// Where a node's code runs: per pixel (the surface or the image), or per vertex (its
/// Vertex Offset).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ctx {
    Pixel,
    Vertex,
}

/// A node.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum NodeKind {
    // The shader's result.
    SurfaceOutput,
    PostOutput,
    // What the shader is given.
    Uv,
    /// The mesh's second texture coordinates.
    Uv1,
    /// The mesh's vertex colour.
    VertexColor,
    Time,
    WorldPosition,
    Normal,
    ViewDirection,
    /// Post: the image at a point.
    SceneColor,
    /// Post: the distance from the camera at a point (meters).
    SceneDepth,
    // Values.
    Number(f32),
    Color([f32; 4]),
    Vector([f32; 4]),
    /// A property of the shader, set by each material; `value`: its default.
    Property {
        name: String,
        kind: PropKind,
        value: [f32; 4],
    },
    // Maths, component by component.
    Add,
    Subtract,
    Multiply,
    Divide,
    Lerp,
    OneMinus,
    Negate,
    Abs,
    Fract,
    Floor,
    Sin,
    Cos,
    Power,
    Min,
    Max,
    Saturate,
    Step,
    Smoothstep,
    Clamp,
    /// From one range to another.
    Remap,
    Sqrt,
    /// What's left dividing by B (wrapping round, also below 0).
    Modulo,
    Round,
    Sign,
    Exp,
    Log,
    Tan,
    /// The angle of (X, Y), in radians.
    Atan2,
    // Vectors.
    Dot,
    Length,
    Normalize,
    Split,
    Combine,
    /// How much a surface faces away from the camera (rims, glass).
    Fresnel,
    Distance,
    Cross,
    Reflect,
    // Logic.
    /// 1 where A compares to B as asked, 0 elsewhere.
    Compare(CompareOp),
    /// True where Predicate is over 0.5, False elsewhere.
    Branch,
    // UV.
    TilingOffset,
    /// Turned about Center by Angle (radians).
    RotateUv,
    /// Distance from Center and the angle round it (0 to 1).
    PolarCoordinates,
    // Noise (2D, by UV times Scale).
    ValueNoise,
    /// Perlin's.
    GradientNoise,
    /// Cells: the distance to the nearest cell's point, and a number for that cell.
    Voronoi,
    /// WGSL of its own: an expression of `a`, `b`, `c` and `d` (`vec4<f32>` each), or a
    /// function's body that returns one.
    Custom {
        code: String,
    },
}

/// Where a node goes in the Add Node menu.
pub const CATEGORIES: &[(&str, &[&str])] = &[
    (
        "Input",
        &[
            "UV",
            "UV1",
            "Vertex Color",
            "Time",
            "World Position",
            "Normal",
            "View Direction",
            "Scene Color",
            "Scene Depth",
        ],
    ),
    (
        "Value",
        &[
            "Number",
            "Color",
            "Vector",
            "Float Property",
            "Range Property",
            "Color Property",
            "HDR Color Property",
            "Vector Property",
            "Texture Property",
        ],
    ),
    (
        "Math",
        &[
            "Add",
            "Subtract",
            "Multiply",
            "Divide",
            "Lerp",
            "One Minus",
            "Negate",
            "Abs",
            "Fract",
            "Floor",
            "Sin",
            "Cos",
            "Power",
            "Min",
            "Max",
            "Saturate",
            "Step",
            "Smoothstep",
            "Clamp",
            "Remap",
            "Sqrt",
            "Modulo",
            "Round",
            "Sign",
            "Exp",
            "Log",
            "Tan",
            "Atan2",
        ],
    ),
    (
        "Vector",
        &[
            "Dot",
            "Length",
            "Normalize",
            "Split",
            "Combine",
            "Fresnel",
            "Distance",
            "Cross",
            "Reflect",
        ],
    ),
    ("Logic", &["Compare", "Branch"]),
    (
        "UV",
        &["Tiling And Offset", "Rotate UV", "Polar Coordinates"],
    ),
    ("Noise", &["Value Noise", "Gradient Noise", "Voronoi"]),
    ("Custom", &["Custom Function"]),
];

/// What a node of the menu (by its title) does, in a line.
pub fn node_doc(title: &str) -> &'static str {
    match title {
        "UV" => "The mesh's texture coordinates.",
        "UV1" => "The mesh's second texture coordinates (lightmaps, details).",
        "Vertex Color" => "The colour painted on the mesh's vertices.",
        "Time" => "Seconds since the game started: for things that move.",
        "World Position" => "Where the point is in the world, in meters.",
        "Normal" => "The way the surface faces, in the world.",
        "View Direction" => "From the point towards the camera.",
        "Scene Color" => {
            "Post-processing: the image at a point (the screen's UV when nothing's linked)."
        }
        "Scene Depth" => {
            "Post-processing: how far from the camera the image is at a point, in meters."
        }
        "Number" => "A number, set on the node.",
        "Color" => "A colour, set on the node.",
        "Vector" => "Four numbers, set on the node.",
        "Float Property" => "A number each material using the shader sets.",
        "Range Property" => "A number between two others, each material setting it with a slider.",
        "Color Property" => "A colour each material using the shader sets.",
        "HDR Color Property" => "A colour brighter than white (for glows), set by each material.",
        "Vector Property" => "Four numbers each material using the shader sets.",
        "Texture Property" => {
            "A texture each material sets, read at UV: its colour, channels and normal."
        }
        "Add" => "A + B, component by component.",
        "Subtract" => "A − B, component by component.",
        "Multiply" => "A × B, component by component (a colour by a number tints it).",
        "Divide" => "A ÷ B, component by component.",
        "Lerp" => "From A to B as T goes from 0 to 1.",
        "One Minus" => "1 − In: 0 becomes 1 and 1 becomes 0.",
        "Negate" => "−In.",
        "Abs" => "In without its sign.",
        "Fract" => "What's after the point: In − Floor(In).",
        "Floor" => "In rounded down.",
        "Sin" => "The sine of In (radians): waves between −1 and 1.",
        "Cos" => "The cosine of In (radians).",
        "Power" => "Base to the power of Exponent.",
        "Min" => "The smaller of A and B.",
        "Max" => "The larger of A and B.",
        "Saturate" => "In kept between 0 and 1.",
        "Step" => "0 below Edge, 1 from it on.",
        "Smoothstep" => "0 below Edge 0, 1 above Edge 1, smoothly between.",
        "Clamp" => "In kept between Min and Max.",
        "Remap" => "In, from one range (From Min to From Max) to another (To Min to To Max).",
        "Sqrt" => "The square root of In.",
        "Modulo" => "What's left dividing A by B (wrapping round, also below 0).",
        "Round" => "In rounded to the nearest whole number.",
        "Sign" => "−1, 0 or 1: the sign of In.",
        "Exp" => "e to the power of In.",
        "Log" => "The natural logarithm of In.",
        "Tan" => "The tangent of In (radians).",
        "Atan2" => "The angle of (X, Y), in radians.",
        "Dot" => "A · B: how much two directions agree (1 the same, 0 square, −1 opposite).",
        "Length" => "How long the vector In is.",
        "Normalize" => "In made one long, keeping its direction.",
        "Split" => "A vector's X, Y, Z and W apart.",
        "Combine" => "A vector from X, Y, Z and W.",
        "Fresnel" => "How much a surface faces away from the camera: rims, glass.",
        "Distance" => "How far A is from B.",
        "Cross" => "A × B: the direction square to both.",
        "Reflect" => "In bounced off a surface facing Normal.",
        "Compare" => "1 where A compares to B as asked (set on the node), 0 elsewhere.",
        "Branch" => "True where Predicate is over 0.5, False elsewhere.",
        "Tiling And Offset" => "UV repeated (Tiling) and moved (Offset).",
        "Rotate UV" => "UV turned by Angle (radians) about Center.",
        "Polar Coordinates" => "UV as a distance from Center and an angle round it.",
        "Value Noise" => "Blocky random values over UV, Scale cells across.",
        "Gradient Noise" => "Smooth random values over UV (Perlin), Scale cells across.",
        "Voronoi" => {
            "Cells over UV: the distance to the nearest cell's point, and a value per cell."
        }
        "Custom Function" => "WGSL of your own, from A, B, C and D.",
        _ => "",
    }
}

impl NodeKind {
    /// A new node from its menu title.
    pub fn from_title(title: &str) -> Option<NodeKind> {
        use NodeKind as N;
        let prop = |name: &str, kind: PropKind, value: [f32; 4]| N::Property {
            name: name.to_owned(),
            kind,
            value,
        };
        Some(match title {
            "UV" => N::Uv,
            "UV1" => N::Uv1,
            "Vertex Color" => N::VertexColor,
            "Time" => N::Time,
            "World Position" => N::WorldPosition,
            "Normal" => N::Normal,
            "View Direction" => N::ViewDirection,
            "Scene Color" => N::SceneColor,
            "Scene Depth" => N::SceneDepth,
            "Number" => N::Number(1.0),
            "Color" => N::Color([1.0; 4]),
            "Vector" => N::Vector([0.0; 4]),
            "Float Property" => prop("value", PropKind::Float, [0.0; 4]),
            "Range Property" => prop("amount", PropKind::Range(0.0, 1.0), [0.5; 4]),
            "Color Property" => prop("color", PropKind::Color, [1.0; 4]),
            "HDR Color Property" => prop("glow", PropKind::HdrColor, [1.0; 4]),
            "Vector Property" => prop("vector", PropKind::Vector, [0.0; 4]),
            "Texture Property" => prop("texture", PropKind::Texture(TexDefault::White), [0.0; 4]),
            "Add" => N::Add,
            "Subtract" => N::Subtract,
            "Multiply" => N::Multiply,
            "Divide" => N::Divide,
            "Lerp" => N::Lerp,
            "One Minus" => N::OneMinus,
            "Negate" => N::Negate,
            "Abs" => N::Abs,
            "Fract" => N::Fract,
            "Floor" => N::Floor,
            "Sin" => N::Sin,
            "Cos" => N::Cos,
            "Power" => N::Power,
            "Min" => N::Min,
            "Max" => N::Max,
            "Saturate" => N::Saturate,
            "Step" => N::Step,
            "Smoothstep" => N::Smoothstep,
            "Dot" => N::Dot,
            "Length" => N::Length,
            "Normalize" => N::Normalize,
            "Split" => N::Split,
            "Combine" => N::Combine,
            "Fresnel" => N::Fresnel,
            "Clamp" => N::Clamp,
            "Remap" => N::Remap,
            "Sqrt" => N::Sqrt,
            "Modulo" => N::Modulo,
            "Round" => N::Round,
            "Sign" => N::Sign,
            "Exp" => N::Exp,
            "Log" => N::Log,
            "Tan" => N::Tan,
            "Atan2" => N::Atan2,
            "Distance" => N::Distance,
            "Cross" => N::Cross,
            "Reflect" => N::Reflect,
            "Compare" => N::Compare(CompareOp::Greater),
            "Branch" => N::Branch,
            "Tiling And Offset" => N::TilingOffset,
            "Rotate UV" => N::RotateUv,
            "Polar Coordinates" => N::PolarCoordinates,
            "Value Noise" => N::ValueNoise,
            "Gradient Noise" => N::GradientNoise,
            "Voronoi" => N::Voronoi,
            "Custom Function" => N::Custom {
                code: "a * b".to_owned(),
            },
            _ => return None,
        })
    }

    /// The node's title.
    pub fn title(&self) -> String {
        use NodeKind as N;
        match self {
            N::SurfaceOutput => "Surface".into(),
            N::PostOutput => "Image".into(),
            N::Uv => "UV".into(),
            N::Uv1 => "UV1".into(),
            N::VertexColor => "Vertex Color".into(),
            N::Time => "Time".into(),
            N::WorldPosition => "World Position".into(),
            N::Normal => "Normal".into(),
            N::ViewDirection => "View Direction".into(),
            N::SceneColor => "Scene Color".into(),
            N::SceneDepth => "Scene Depth".into(),
            N::Number(_) => "Number".into(),
            N::Color(_) => "Color".into(),
            N::Vector(_) => "Vector".into(),
            N::Property { name, .. } => name.clone(),
            N::OneMinus => "One Minus".into(),
            N::Compare(op) => format!("Compare {}", op.symbol()),
            N::TilingOffset => "Tiling And Offset".into(),
            N::RotateUv => "Rotate UV".into(),
            N::PolarCoordinates => "Polar Coordinates".into(),
            N::ValueNoise => "Value Noise".into(),
            N::GradientNoise => "Gradient Noise".into(),
            N::Custom { .. } => "Custom Function".into(),
            other => format!("{other:?}"),
        }
    }

    /// Its inputs: names and the value each takes when nothing's linked to it.
    pub fn inputs(&self) -> &'static [(&'static str, f32)] {
        use NodeKind as N;
        match self {
            N::SurfaceOutput => &[
                ("Albedo", 1.0),
                ("Alpha", 1.0),
                ("Normal", 0.0),
                ("Metallic", 0.0),
                ("Smoothness", 0.5),
                ("Occlusion", 1.0),
                ("Emission", 0.0),
                ("Vertex Offset", 0.0),
            ],
            N::PostOutput => &[("Color", 0.0)],
            N::SceneColor | N::SceneDepth => &[("UV", 0.0)],
            N::Property {
                kind: PropKind::Texture(_),
                ..
            } => &[("UV", 0.0)],
            N::Add | N::Subtract => &[("A", 0.0), ("B", 0.0)],
            N::Multiply | N::Divide => &[("A", 1.0), ("B", 1.0)],
            N::Lerp => &[("A", 0.0), ("B", 1.0), ("T", 0.5)],
            N::OneMinus | N::Negate | N::Abs | N::Fract | N::Floor | N::Sin | N::Cos => {
                &[("In", 0.0)]
            }
            N::Saturate | N::Length | N::Normalize => &[("In", 0.0)],
            N::Power => &[("Base", 1.0), ("Exponent", 2.0)],
            N::Min | N::Max => &[("A", 0.0), ("B", 0.0)],
            N::Step => &[("Edge", 0.5), ("In", 0.0)],
            N::Smoothstep => &[("Edge 0", 0.0), ("Edge 1", 1.0), ("In", 0.0)],
            N::Dot => &[("A", 0.0), ("B", 0.0)],
            N::Split => &[("In", 0.0)],
            N::Combine => &[("X", 0.0), ("Y", 0.0), ("Z", 0.0), ("W", 1.0)],
            N::Fresnel => &[("Power", 5.0)],
            N::Clamp => &[("In", 0.0), ("Min", 0.0), ("Max", 1.0)],
            N::Remap => &[
                ("In", 0.0),
                ("From Min", 0.0),
                ("From Max", 1.0),
                ("To Min", 0.0),
                ("To Max", 1.0),
            ],
            N::Sqrt | N::Round | N::Sign | N::Exp | N::Log | N::Tan => &[("In", 0.0)],
            N::Modulo => &[("A", 0.0), ("B", 1.0)],
            N::Atan2 => &[("Y", 0.0), ("X", 1.0)],
            N::Distance | N::Cross => &[("A", 0.0), ("B", 0.0)],
            N::Reflect => &[("In", 0.0), ("Normal", 1.0)],
            N::Compare(_) => &[("A", 0.0), ("B", 0.0)],
            N::Branch => &[("Predicate", 0.0), ("True", 1.0), ("False", 0.0)],
            N::TilingOffset => &[("UV", 0.0), ("Tiling", 1.0), ("Offset", 0.0)],
            N::RotateUv => &[("UV", 0.0), ("Center", 0.5), ("Angle", 0.0)],
            N::PolarCoordinates => &[("UV", 0.0), ("Center", 0.5)],
            N::ValueNoise | N::GradientNoise | N::Voronoi => &[("UV", 0.0), ("Scale", 10.0)],
            N::Custom { .. } => &[("A", 0.0), ("B", 0.0), ("C", 0.0), ("D", 0.0)],
            _ => &[],
        }
    }

    /// Its outputs' names.
    pub fn outputs(&self) -> &'static [&'static str] {
        use NodeKind as N;
        match self {
            N::SurfaceOutput | N::PostOutput => &[],
            N::Property {
                kind: PropKind::Texture(_),
                ..
            } => &["RGBA", "RGB", "R", "G", "B", "A", "Normal"],
            N::Split => &["X", "Y", "Z", "W"],
            N::Voronoi => &["Distance", "Cell"],
            _ => &["Out"],
        }
    }

    fn is_output(&self) -> bool {
        matches!(self, NodeKind::SurfaceOutput | NodeKind::PostOutput)
    }
}

/// A node in a graph: what it is, where it sits (canvas points) and the values of its inputs
/// that nothing's linked to (by input index; missing: the input's default).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GraphNode {
    pub id: u32,
    pub kind: NodeKind,
    pub pos: [f32; 2],
    #[serde(default)]
    pub values: BTreeMap<u8, f32>,
}

/// A link: an output of one node into an input of another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Link {
    pub from: u32,
    pub output: u8,
    pub to: u32,
    pub input: u8,
}

/// A shader graph.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShaderGraph {
    pub name: String,
    pub stage: GraphStage,
    pub unlit: bool,
    pub surface: SurfaceMode,
    /// Meters its Vertex Offset may move things (objects are culled by their bounds grown
    /// by it).
    pub bounds: f32,
    pub nodes: Vec<GraphNode>,
    pub links: Vec<Link>,
}

impl Default for ShaderGraph {
    /// A lit surface whose albedo is a colour property.
    fn default() -> Self {
        ShaderGraph {
            name: "Custom/New Graph".to_owned(),
            stage: GraphStage::Surface,
            unlit: false,
            surface: SurfaceMode::Opaque,
            bounds: 0.0,
            nodes: vec![
                GraphNode {
                    id: 1,
                    kind: NodeKind::SurfaceOutput,
                    pos: [420.0, 80.0],
                    values: BTreeMap::new(),
                },
                GraphNode {
                    id: 2,
                    kind: NodeKind::Property {
                        name: "base_color".to_owned(),
                        kind: PropKind::Color,
                        value: [1.0; 4],
                    },
                    pos: [120.0, 80.0],
                    values: BTreeMap::new(),
                },
            ],
            links: vec![Link {
                from: 2,
                output: 0,
                to: 1,
                input: 0,
            }],
        }
    }
}

/// Builds a graph a node and a link at a time (the built-in shaders' graphs).
struct Builder {
    g: ShaderGraph,
}

impl Builder {
    fn new(name: &str, unlit: bool) -> Builder {
        Builder {
            g: ShaderGraph {
                name: name.to_owned(),
                stage: GraphStage::Surface,
                unlit,
                surface: SurfaceMode::Opaque,
                bounds: 0.0,
                nodes: Vec::new(),
                links: Vec::new(),
            },
        }
    }

    /// A node at `pos`, its unlinked inputs set to `values`; its id.
    fn node(&mut self, kind: NodeKind, pos: [f32; 2], values: &[(u8, f32)]) -> u32 {
        let id = self.g.next_id();
        self.g.nodes.push(GraphNode {
            id,
            kind,
            pos,
            values: values.iter().copied().collect(),
        });
        id
    }

    /// A property of the shader (`value` its default).
    fn prop(&mut self, name: &str, kind: PropKind, value: [f32; 4], pos: [f32; 2]) -> u32 {
        self.node(
            NodeKind::Property {
                name: name.to_owned(),
                kind,
                value,
            },
            pos,
            &[],
        )
    }

    fn link(&mut self, from: u32, output: u8, to: u32, input: u8) {
        self.g.links.push(Link {
            from,
            output,
            to,
            input,
        });
    }

    /// `a` times `b` (their first outputs, unless given), at `pos`.
    fn multiply(&mut self, a: (u32, u8), b: (u32, u8), pos: [f32; 2]) -> u32 {
        let m = self.node(NodeKind::Multiply, pos, &[]);
        self.link(a.0, a.1, m, 0);
        self.link(b.0, b.1, m, 1);
        m
    }

    /// Base Color times Base Map times the vertex colour: the surface's albedo and alpha.
    fn base(&mut self, out: u32) {
        let color = self.prop("base_color", PropKind::Color, [1.0; 4], [0.0, 0.0]);
        let map = self.prop(
            "base_map",
            PropKind::Texture(TexDefault::White),
            [0.0; 4],
            [0.0, 90.0],
        );
        let vertex = self.node(NodeKind::VertexColor, [0.0, 250.0], &[]);
        let tinted = self.multiply((map, 0), (color, 0), [240.0, 40.0]);
        let albedo = self.multiply((tinted, 0), (vertex, 0), [440.0, 40.0]);
        self.link(albedo, 0, out, 0);
        let split = self.node(NodeKind::Split, [640.0, 120.0], &[]);
        self.link(albedo, 0, split, 0);
        self.link(split, 3, out, 1);
    }
}

impl ShaderGraph {
    /// Standard as a graph: the same properties (a material keeps its values switching to
    /// it), the same surface: Base Color times Base Map and the vertex colour, Metallic,
    /// Smoothness and Occlusion through the Mask Map (R, A, G), the Normal Map scaled by
    /// Normal Scale, Emission times its intensity and Emission Map. Its Specular Highlights
    /// and Reflections switches are every lit shader's.
    pub fn standard() -> ShaderGraph {
        let mut b = Builder::new("Custom/Standard Graph", false);
        let out = b.node(NodeKind::SurfaceOutput, [900.0, 300.0], &[]);
        b.base(out);
        let r01 = PropKind::Range(0.0, 1.0);
        let mask = b.prop(
            "mask_map",
            PropKind::Texture(TexDefault::White),
            [0.0; 4],
            [0.0, 380.0],
        );
        let metallic = b.prop("metallic", r01, [0.0; 4], [0.0, 540.0]);
        let m = b.multiply((metallic, 0), (mask, 2), [440.0, 380.0]);
        b.link(m, 0, out, 3);
        let smoothness = b.prop("smoothness", r01, [0.5; 4], [0.0, 620.0]);
        let s = b.multiply((smoothness, 0), (mask, 5), [440.0, 460.0]);
        b.link(s, 0, out, 4);
        let occlusion = b.prop("occlusion", r01, [1.0; 4], [0.0, 700.0]);
        // From no darkening (1) to the mask's, by Occlusion.
        let o = b.node(NodeKind::Lerp, [440.0, 540.0], &[(0, 1.0)]);
        b.link(mask, 3, o, 1);
        b.link(occlusion, 0, o, 2);
        b.link(o, 0, out, 5);
        let normal = b.prop(
            "normal_map",
            PropKind::Texture(TexDefault::Normal),
            [0.0; 4],
            [0.0, 800.0],
        );
        let scale = b.prop(
            "normal_scale",
            PropKind::Range(0.0, 4.0),
            [1.0; 4],
            [0.0, 960.0],
        );
        let by = b.node(NodeKind::Combine, [240.0, 900.0], &[(2, 1.0), (3, 0.0)]);
        b.link(scale, 0, by, 0);
        b.link(scale, 0, by, 1);
        let n = b.multiply((normal, 6), (by, 0), [440.0, 820.0]);
        b.link(n, 0, out, 2);
        let emission = b.prop(
            "emission",
            PropKind::Color,
            [0.0, 0.0, 0.0, 1.0],
            [0.0, 1060.0],
        );
        let intensity = b.prop(
            "emission_intensity",
            PropKind::Range(0.0, 100.0),
            [1.0; 4],
            [0.0, 1150.0],
        );
        let emission_map = b.prop(
            "emission_map",
            PropKind::Texture(TexDefault::White),
            [0.0; 4],
            [0.0, 1240.0],
        );
        let e = b.multiply((emission, 0), (intensity, 0), [240.0, 1100.0]);
        let e = b.multiply((e, 0), (emission_map, 1), [440.0, 1140.0]);
        b.link(e, 0, out, 6);
        b.g
    }

    /// Unlit as a graph: Base Color times Base Map and the vertex colour, as it is.
    pub fn unlit() -> ShaderGraph {
        let mut b = Builder::new("Custom/Unlit Graph", true);
        let out = b.node(NodeKind::SurfaceOutput, [900.0, 80.0], &[]);
        b.base(out);
        b.g
    }
}

/// Whether a file's text is a graph (RON) rather than a `.ushader`.
pub fn is_graph(text: &str) -> bool {
    text.trim_start().starts_with('(')
}

impl ShaderGraph {
    pub fn from_ron(text: &str) -> Result<ShaderGraph, String> {
        ron::from_str(text).map_err(|e| e.to_string())
    }

    pub fn to_ron(&self) -> Result<String, String> {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())
            .map_err(|e| e.to_string())
    }

    /// A post-processing graph: its image output.
    pub fn post() -> ShaderGraph {
        ShaderGraph {
            name: "Custom/New Effect Graph".to_owned(),
            stage: GraphStage::Post,
            nodes: vec![
                GraphNode {
                    id: 1,
                    kind: NodeKind::PostOutput,
                    pos: [420.0, 80.0],
                    values: BTreeMap::new(),
                },
                GraphNode {
                    id: 2,
                    kind: NodeKind::SceneColor,
                    pos: [120.0, 80.0],
                    values: BTreeMap::new(),
                },
            ],
            links: vec![Link {
                from: 2,
                output: 0,
                to: 1,
                input: 0,
            }],
            ..Default::default()
        }
    }

    pub fn node(&self, id: u32) -> Option<&GraphNode> {
        self.nodes.iter().find(|n| n.id == id)
    }

    /// An id no node has.
    pub fn next_id(&self) -> u32 {
        self.nodes.iter().map(|n| n.id).max().unwrap_or(0) + 1
    }

    /// The link into `input` of node `to`, if any.
    pub fn link_into(&self, to: u32, input: u8) -> Option<&Link> {
        self.links.iter().find(|l| l.to == to && l.input == input)
    }

    /// Links `from`'s output into `to`'s input (replacing what was there), unless it would make
    /// a loop. Whether it did.
    pub fn connect(&mut self, from: u32, output: u8, to: u32, input: u8) -> bool {
        if from == to || self.depends_on(from, to) {
            return false;
        }
        self.links.retain(|l| !(l.to == to && l.input == input));
        self.links.push(Link {
            from,
            output,
            to,
            input,
        });
        true
    }

    /// Whether node `a` (through its inputs) reads node `b`.
    fn depends_on(&self, a: u32, b: u32) -> bool {
        let mut todo = vec![a];
        let mut seen = HashSet::new();
        while let Some(n) = todo.pop() {
            if n == b {
                return true;
            }
            if seen.insert(n) {
                todo.extend(self.links.iter().filter(|l| l.to == n).map(|l| l.from));
            }
        }
        false
    }

    /// Removes a node and its links (not the output).
    pub fn remove(&mut self, id: u32) {
        if self.node(id).is_some_and(|n| n.kind.is_output()) {
            return;
        }
        self.nodes.retain(|n| n.id != id);
        self.links.retain(|l| l.from != id && l.to != id);
    }

    /// The `.ushader` text the graph makes.
    pub fn to_shader(&self) -> Result<String, String> {
        let output_kind = match self.stage {
            GraphStage::Surface => NodeKind::SurfaceOutput,
            GraphStage::Post => NodeKind::PostOutput,
        };
        let out = self
            .nodes
            .iter()
            .find(|n| n.kind == output_kind)
            .ok_or("the graph has no output node")?;
        // The nodes the output reads, dependencies first: per pixel, and (its Vertex Offset)
        // per vertex.
        let vertex_link = (self.stage == GraphStage::Surface)
            .then(|| self.link_into(out.id, VERTEX_OFFSET).copied())
            .flatten();
        let mut order: Vec<u32> = Vec::new();
        let mut state: HashMap<u32, bool> = HashMap::new();
        for l in self
            .links
            .iter()
            .filter(|l| l.to == out.id && Some(**l) != vertex_link)
        {
            if self.node(l.from).is_some() {
                self.visit(l.from, &mut order, &mut state)?;
            }
        }
        order.push(out.id);
        let mut vertex_order: Vec<u32> = Vec::new();
        if let Some(l) = vertex_link {
            let mut state: HashMap<u32, bool> = HashMap::new();
            self.visit(l.from, &mut vertex_order, &mut state)?;
        }
        let mut s = String::new();
        s.push_str("// Made by a shader graph: edit the graph, not this text.\n");
        s.push_str(&format!("shader \"{}\" {{\n", self.name.replace('"', "'")));
        match self.stage {
            GraphStage::Surface => {
                let lighting = if self.unlit { "unlit" } else { "lit" };
                let surface = match self.surface {
                    SurfaceMode::Opaque => "opaque",
                    SurfaceMode::Cutout => "cutout",
                    SurfaceMode::Transparent => "transparent",
                    SurfaceMode::Fade => "fade",
                    SurfaceMode::Additive => "additive",
                };
                s.push_str(&format!(
                    "    lighting: {lighting},\n    surface: {surface},\n"
                ));
                if vertex_link.is_some() && self.bounds > 0.0 {
                    s.push_str(&format!("    bounds: {:?},\n", self.bounds));
                }
            }
            GraphStage::Post => s.push_str("    stage: post,\n"),
        }
        s.push_str("}\n\nproperties {\n");
        let mut declared: HashSet<String> = HashSet::new();
        for id in order.iter().chain(&vertex_order) {
            let Some(n) = self.node(*id) else { continue };
            if let NodeKind::Property { name, kind, value } = &n.kind {
                if !is_identifier(name) {
                    return Err(format!(
                        "\"{name}\" isn't a property name (letters, digits, _)"
                    ));
                }
                if !declared.insert(name.clone()) {
                    continue;
                }
                let v = |x: f32| format!("{x:?}");
                let tuple = format!(
                    "({}, {}, {}, {})",
                    v(value[0]),
                    v(value[1]),
                    v(value[2]),
                    v(value[3])
                );
                let decl = match kind {
                    PropKind::Float => format!("Float = {}", v(value[0])),
                    PropKind::Range(a, b) => {
                        format!("Range({}, {}) = {}", v(*a), v(*b), v(value[0]))
                    }
                    PropKind::Color => format!("Color = {tuple}"),
                    PropKind::HdrColor => format!("Color(hdr) = {tuple}"),
                    PropKind::Vector => format!("Vector = {tuple}"),
                    PropKind::Texture(d) => format!(
                        "Texture2D = {}",
                        match d {
                            TexDefault::White => "white",
                            TexDefault::Black => "black",
                            TexDefault::Gray => "gray",
                            TexDefault::Normal => "normal",
                        }
                    ),
                };
                s.push_str(&format!("    {name}: {decl},\n"));
            }
        }
        s.push_str("}\n\n");
        // Helper functions the nodes call (noise, custom code), once each.
        s.push_str(&self.helpers(order.iter().chain(&vertex_order)));
        if let Some(l) = vertex_link {
            s.push_str("fn vertex(in: VertexInput) -> Vertex {\n    var v = vertex_of(in);\n");
            for id in &vertex_order {
                let Some(n) = self.node(*id) else { continue };
                let args = self.args(n);
                for (k, expr) in self.expressions(n, &args, Ctx::Vertex)?.iter().enumerate() {
                    s.push_str(&format!("    let n{}_{k} = {expr};\n", n.id));
                }
            }
            s.push_str(&format!(
                "    v.position = v.position + n{}_{}.xyz;\n    return v;\n}}\n\n",
                l.from, l.output
            ));
        }
        let (head, input_name) = match self.stage {
            GraphStage::Surface => (
                "fn surface(in: SurfaceInput) -> Surface {\n    var s = default_surface();\n",
                "in",
            ),
            GraphStage::Post => ("fn post(in: PostInput) -> vec4<f32> {\n", "in"),
        };
        s.push_str(head);
        let _ = input_name;
        for id in &order {
            let Some(n) = self.node(*id) else { continue };
            if n.kind.is_output() {
                continue;
            }
            let args = self.args(n);
            for (k, expr) in self.expressions(n, &args, Ctx::Pixel)?.iter().enumerate() {
                s.push_str(&format!("    let n{}_{k} = {expr};\n", n.id));
            }
        }
        let args = self.args(out);
        match self.stage {
            GraphStage::Surface => {
                let field = |i: usize, f: &str, swizzle: &str| {
                    self.link_into(out.id, i as u8)
                        .map(|_| format!("    s.{f} = {}{swizzle};\n", args[i]))
                        .unwrap_or_default()
                };
                s.push_str(&field(0, "albedo", ".rgb"));
                s.push_str(&field(1, "alpha", ".x"));
                s.push_str(&field(2, "normal", ".xyz"));
                s.push_str(&field(3, "metallic", ".x"));
                s.push_str(&field(4, "smoothness", ".x"));
                s.push_str(&field(5, "occlusion", ".x"));
                s.push_str(&field(6, "emission", ".rgb"));
                s.push_str("    return s;\n}\n");
            }
            GraphStage::Post => {
                if self.link_into(out.id, 0).is_some() {
                    s.push_str(&format!("    return {};\n}}\n", args[0]));
                } else {
                    s.push_str("    return in.color;\n}\n");
                }
            }
        }
        Ok(s)
    }

    /// Depth-first from `id` through its inputs: `order` gets dependencies first. A node met
    /// again while it's being visited closes a loop.
    fn visit(
        &self,
        id: u32,
        order: &mut Vec<u32>,
        state: &mut HashMap<u32, bool>,
    ) -> Result<(), String> {
        match state.get(&id) {
            Some(true) => return Ok(()),
            Some(false) => return Err("the graph has a loop".to_owned()),
            None => {}
        }
        state.insert(id, false);
        for l in self.links.iter().filter(|l| l.to == id) {
            if self.node(l.from).is_some() {
                self.visit(l.from, order, state)?;
            }
        }
        state.insert(id, true);
        order.push(id);
        Ok(())
    }

    /// Each input's expression: the linked output's variable, or the node's value, splatted.
    fn args(&self, n: &GraphNode) -> Vec<String> {
        n.kind
            .inputs()
            .iter()
            .enumerate()
            .map(|(i, (_, default))| match self.link_into(n.id, i as u8) {
                Some(l) => format!("n{}_{}", l.from, l.output),
                None => {
                    let v = n.values.get(&(i as u8)).copied().unwrap_or(*default);
                    // The surface's normal defaults to the mesh's (tangent space).
                    if n.kind == NodeKind::SurfaceOutput && i == 2 {
                        "vec4<f32>(0.0, 0.0, 1.0, 0.0)".to_owned()
                    } else if n
                        .kind
                        .inputs()
                        .get(i)
                        .is_some_and(|(name, _)| *name == "UV")
                    {
                        "vec4<f32>(in.uv, 0.0, 0.0)".to_owned()
                    } else {
                        format!("vec4<f32>({v:?})")
                    }
                }
            })
            .collect()
    }

    /// The WGSL functions `nodes` call, each once.
    fn helpers<'a>(&self, nodes: impl Iterator<Item = &'a u32>) -> String {
        let mut out = String::new();
        let mut noise = false;
        for id in nodes {
            let Some(n) = self.node(*id) else { continue };
            match &n.kind {
                NodeKind::ValueNoise
                | NodeKind::GradientNoise
                | NodeKind::Voronoi
                | NodeKind::RotateUv => noise = true,
                NodeKind::Custom { code } => {
                    let body = if code.contains("return") {
                        code.clone()
                    } else {
                        format!("return {};", code.trim().trim_end_matches(';'))
                    };
                    out.push_str(&format!(
                        "fn graph_custom_{}(a: vec4<f32>, b: vec4<f32>, c: vec4<f32>, d: vec4<f32>) -> vec4<f32> {{\n    {body}\n}}\n\n",
                        n.id
                    ));
                }
                _ => {}
            }
        }
        if noise {
            out.insert_str(0, NOISE);
        }
        out
    }

    /// The expressions (each a `vec4<f32>`) a node's outputs are.
    fn expressions(&self, n: &GraphNode, a: &[String], ctx: Ctx) -> Result<Vec<String>, String> {
        use NodeKind as N;
        let post = self.stage == GraphStage::Post;
        let vertex = ctx == Ctx::Vertex;
        if vertex
            && matches!(
                n.kind,
                N::ViewDirection | N::Fresnel | N::SceneColor | N::SceneDepth
            )
        {
            return Err(format!(
                "{} isn't known where vertices are moved (the Vertex Offset)",
                n.kind.title()
            ));
        }
        let surface_only = |what: &str| -> Result<Vec<String>, String> {
            Err(format!(
                "{what} is for surface graphs, not post-processing ones"
            ))
        };
        let post_only = |what: &str| -> Result<Vec<String>, String> {
            Err(format!("{what} is for post-processing graphs"))
        };
        let one = |e: String| Ok(vec![e]);
        let splat = |e: String| Ok(vec![format!("vec4<f32>({e})")]);
        let v4 =
            |v: &[f32; 4]| format!("vec4<f32>({:?}, {:?}, {:?}, {:?})", v[0], v[1], v[2], v[3]);
        match &n.kind {
            N::SurfaceOutput | N::PostOutput => Ok(Vec::new()),
            N::Uv => one("vec4<f32>(in.uv, 0.0, 0.0)".into()),
            N::Uv1 if post => surface_only("UV1"),
            N::Uv1 => one("vec4<f32>(in.uv1, 0.0, 0.0)".into()),
            N::VertexColor if post => surface_only("Vertex Color"),
            N::VertexColor => one("in.color".into()),
            N::Time => splat("in.time".into()),
            N::WorldPosition if post => surface_only("World Position"),
            N::WorldPosition => one("vec4<f32>(in.world, 1.0)".into()),
            N::Normal if post => surface_only("Normal"),
            N::Normal => one("vec4<f32>(in.normal, 0.0)".into()),
            N::ViewDirection if post => surface_only("View Direction"),
            N::ViewDirection => one("vec4<f32>(in.view_dir, 0.0)".into()),
            N::SceneColor if !post => post_only("Scene Color"),
            N::SceneColor => one(format!("scene({}.xy)", a[0])),
            N::SceneDepth if !post => post_only("Scene Depth"),
            N::SceneDepth => splat(format!("scene_depth({}.xy)", a[0])),
            N::Number(x) => splat(format!("{x:?}")),
            N::Color(c) | N::Vector(c) => one(v4(c)),
            N::Property { name, kind, .. } => match kind {
                PropKind::Float | PropKind::Range(..) => splat(format!("props.{name}")),
                PropKind::Color | PropKind::HdrColor | PropKind::Vector => {
                    one(format!("props.{name}"))
                }
                PropKind::Texture(_) => {
                    // Per vertex there are no mip levels to pick from: the largest.
                    let t = if vertex {
                        format!("sample_level({name}, {}.xy, 0.0)", a[0])
                    } else {
                        format!("sample({name}, {}.xy)", a[0])
                    };
                    Ok(vec![
                        t.clone(),
                        format!("vec4<f32>(({t}).rgb, 1.0)"),
                        format!("vec4<f32>(({t}).r)"),
                        format!("vec4<f32>(({t}).g)"),
                        format!("vec4<f32>(({t}).b)"),
                        format!("vec4<f32>(({t}).a)"),
                        format!("vec4<f32>(unpack_normal({t}), 0.0)"),
                    ])
                }
            },
            N::Add => one(format!("{} + {}", a[0], a[1])),
            N::Subtract => one(format!("{} - {}", a[0], a[1])),
            N::Multiply => one(format!("{} * {}", a[0], a[1])),
            N::Divide => one(format!(
                "{} / max(abs({1}), vec4<f32>(1e-6)) * sign({1} + vec4<f32>(1e-12))",
                a[0], a[1]
            )),
            N::Lerp => one(format!("mix({}, {}, {})", a[0], a[1], a[2])),
            N::OneMinus => one(format!("vec4<f32>(1.0) - {}", a[0])),
            N::Negate => one(format!("-{}", a[0])),
            N::Abs => one(format!("abs({})", a[0])),
            N::Fract => one(format!("fract({})", a[0])),
            N::Floor => one(format!("floor({})", a[0])),
            N::Sin => one(format!("sin({})", a[0])),
            N::Cos => one(format!("cos({})", a[0])),
            N::Power => one(format!("pow(max({}, vec4<f32>(0.0)), {})", a[0], a[1])),
            N::Min => one(format!("min({}, {})", a[0], a[1])),
            N::Max => one(format!("max({}, {})", a[0], a[1])),
            N::Saturate => one(format!("clamp({}, vec4<f32>(0.0), vec4<f32>(1.0))", a[0])),
            N::Step => one(format!("step({}, {})", a[0], a[1])),
            N::Smoothstep => one(format!("smoothstep({}, {}, {})", a[0], a[1], a[2])),
            N::Dot => splat(format!("dot({}.xyz, {}.xyz)", a[0], a[1])),
            N::Length => splat(format!("length({}.xyz)", a[0])),
            // (Zero stays zero: `normalize` of a zero vector is an error.)
            N::Normalize => one(format!(
                "vec4<f32>({0}.xyz * inverseSqrt(max(dot({0}.xyz, {0}.xyz), 1e-20)), 0.0)",
                a[0]
            )),
            N::Split => Ok(["x", "y", "z", "w"]
                .iter()
                .map(|c| format!("vec4<f32>({}.{c})", a[0]))
                .collect()),
            N::Combine => one(format!(
                "vec4<f32>({}.x, {}.x, {}.x, {}.x)",
                a[0], a[1], a[2], a[3]
            )),
            N::Fresnel if post => surface_only("Fresnel"),
            N::Fresnel => splat(format!(
                "pow(1.0 - saturate(dot(in.normal, in.view_dir)), {}.x)",
                a[0]
            )),
            N::Clamp => one(format!("clamp({}, {}, {})", a[0], a[1], a[2])),
            N::Remap => one(format!(
                "{3} + ({0} - {1}) / max(abs({2} - {1}), vec4<f32>(1e-6)) * sign({2} - {1} + vec4<f32>(1e-12)) * ({4} - {3})",
                a[0], a[1], a[2], a[3], a[4]
            )),
            N::Sqrt => one(format!("sqrt(max({}, vec4<f32>(0.0)))", a[0])),
            N::Modulo => one(format!(
                "{0} - {1} * floor({0} / max(abs({1}), vec4<f32>(1e-6)) * sign({1} + vec4<f32>(1e-12)))",
                a[0], a[1]
            )),
            N::Round => one(format!("round({})", a[0])),
            N::Sign => one(format!("sign({})", a[0])),
            N::Exp => one(format!("exp({})", a[0])),
            N::Log => one(format!("log(max({}, vec4<f32>(1e-6)))", a[0])),
            N::Tan => one(format!("tan({})", a[0])),
            N::Atan2 => one(format!("atan2({}, {})", a[0], a[1])),
            N::Distance => splat(format!("distance({}.xyz, {}.xyz)", a[0], a[1])),
            N::Cross => one(format!("vec4<f32>(cross({}.xyz, {}.xyz), 0.0)", a[0], a[1])),
            N::Reflect => one(format!(
                "vec4<f32>(reflect({0}.xyz, {1}.xyz * inverseSqrt(max(dot({1}.xyz, {1}.xyz), 1e-20))), 0.0)",
                a[0], a[1]
            )),
            N::Compare(op) => {
                let cond = match op {
                    CompareOp::Equal => format!("abs({} - {}) < vec4<f32>(1e-5)", a[0], a[1]),
                    CompareOp::NotEqual => {
                        format!("abs({} - {}) >= vec4<f32>(1e-5)", a[0], a[1])
                    }
                    op => format!("{} {} {}", a[0], op.symbol(), a[1]),
                };
                one(format!("select(vec4<f32>(0.0), vec4<f32>(1.0), {cond})"))
            }
            N::Branch => one(format!(
                "select({2}, {1}, {0} > vec4<f32>(0.5))",
                a[0], a[1], a[2]
            )),
            N::TilingOffset => one(format!(
                "vec4<f32>({}.xy * {}.xy + {}.xy, 0.0, 0.0)",
                a[0], a[1], a[2]
            )),
            N::RotateUv => one(format!(
                "vec4<f32>(graph_rotate({0}.xy - {1}.xy, {2}.x) + {1}.xy, 0.0, 0.0)",
                a[0], a[1], a[2]
            )),
            N::PolarCoordinates => one(format!(
                "vec4<f32>(length({0}.xy - {1}.xy), atan2(({0}.xy - {1}.xy).y, ({0}.xy - {1}.xy).x) / 6.2831853 + 0.5, 0.0, 0.0)",
                a[0], a[1]
            )),
            N::ValueNoise => splat(format!("graph_value_noise({}.xy * {}.x)", a[0], a[1])),
            N::GradientNoise => splat(format!("graph_gradient_noise({}.xy * {}.x)", a[0], a[1])),
            N::Voronoi => Ok(vec![
                format!("vec4<f32>(graph_voronoi({}.xy * {}.x).x)", a[0], a[1]),
                format!("vec4<f32>(graph_voronoi({}.xy * {}.x).y)", a[0], a[1]),
            ]),
            N::Custom { .. } => one(format!(
                "graph_custom_{}({}, {}, {}, {})",
                n.id, a[0], a[1], a[2], a[3]
            )),
        }
    }
}

/// The Surface output's input that moves vertices.
const VERTEX_OFFSET: u8 = 7;

/// Noise, and turning a point: what the noise and UV nodes call.
const NOISE: &str = "fn graph_hash(p: vec2<f32>) -> f32 {
    return fract(sin(dot(p, vec2<f32>(127.1, 311.7))) * 43758.5453);
}

fn graph_rotate(p: vec2<f32>, a: f32) -> vec2<f32> {
    return vec2<f32>(cos(a) * p.x - sin(a) * p.y, sin(a) * p.x + cos(a) * p.y);
}

fn graph_value_noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = graph_hash(i);
    let b = graph_hash(i + vec2<f32>(1.0, 0.0));
    let c = graph_hash(i + vec2<f32>(0.0, 1.0));
    let d = graph_hash(i + vec2<f32>(1.0, 1.0));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

fn graph_gradient(p: vec2<f32>) -> vec2<f32> {
    let a = graph_hash(p) * 6.2831853;
    return vec2<f32>(cos(a), sin(a));
}

fn graph_gradient_noise(p: vec2<f32>) -> f32 {
    let i = floor(p);
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let n00 = dot(graph_gradient(i), f);
    let n10 = dot(graph_gradient(i + vec2<f32>(1.0, 0.0)), f - vec2<f32>(1.0, 0.0));
    let n01 = dot(graph_gradient(i + vec2<f32>(0.0, 1.0)), f - vec2<f32>(0.0, 1.0));
    let n11 = dot(graph_gradient(i + vec2<f32>(1.0, 1.0)), f - vec2<f32>(1.0, 1.0));
    return mix(mix(n00, n10, u.x), mix(n01, n11, u.x), u.y) * 0.7071 + 0.5;
}

fn graph_voronoi(p: vec2<f32>) -> vec2<f32> {
    let i = floor(p);
    let f = fract(p);
    var best = 8.0;
    var cell = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let g = vec2<f32>(f32(x), f32(y));
            let o = vec2<f32>(graph_hash(i + g), graph_hash(i + g + vec2<f32>(17.0, 31.0)));
            let d = length(g + o - f);
            if (d < best) {
                best = d;
                cell = graph_hash(i + g + vec2<f32>(5.0, 9.0));
            }
        }
    }
    return vec2<f32>(best, cell);
}

";

fn is_identifier(s: &str) -> bool {
    let mut c = s.chars();
    c.next()
        .is_some_and(|f| f.is_ascii_alphabetic() || f == '_')
        && c.all(|x| x.is_ascii_alphanumeric() || x == '_')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shader::{PropertyKind, ShaderDecl};

    fn node(id: u32, kind: NodeKind) -> GraphNode {
        GraphNode {
            id,
            kind,
            pos: [0.0, 0.0],
            values: BTreeMap::new(),
        }
    }

    /// Every node of the menu is made from its title, and says what it does.
    #[test]
    fn every_menu_node_is_made_and_described() {
        for (_, titles) in CATEGORIES {
            for title in *titles {
                assert!(NodeKind::from_title(title).is_some(), "{title}");
                assert!(!node_doc(title).is_empty(), "{title} has no description");
            }
        }
    }

    /// A lit graph's shader has Standard's switches (a material switched to the Standard
    /// graph keeps them); an unlit one has none.
    #[test]
    fn lit_graphs_have_standards_switches() -> Result<(), String> {
        let decl = |g: ShaderGraph| {
            g.to_shader()
                .and_then(|code| ShaderDecl::parse(&code).map_err(|e| e.to_string()))
        };
        let lit = decl(ShaderGraph::standard())?;
        for name in ["specular_highlights", "reflections"] {
            assert!(lit.property(name).is_some_and(|p| p.engine), "{name}");
        }
        let unlit = decl(ShaderGraph::unlit())?;
        assert!(unlit.property("specular_highlights").is_none());
        Ok(())
    }

    #[test]
    fn graphs_make_shaders_with_their_properties() -> Result<(), String> {
        // Albedo: a texture times a colour; emission: a fresnel rim, strength 3.
        let mut g = ShaderGraph::default();
        g.nodes.push(node(
            3,
            NodeKind::Property {
                name: "base_map".into(),
                kind: PropKind::Texture(TexDefault::White),
                value: [0.0; 4],
            },
        ));
        g.nodes.push(node(4, NodeKind::Multiply));
        g.nodes.push(node(5, NodeKind::Fresnel));
        g.nodes.push(node(6, NodeKind::Multiply));
        g.nodes[5].values.insert(1, 3.0);
        assert!(g.connect(3, 0, 4, 0));
        assert!(g.connect(2, 0, 4, 1));
        assert!(g.connect(4, 0, 1, 0), "replaces the colour's link");
        assert!(g.connect(5, 0, 6, 0));
        assert!(g.connect(6, 0, 1, 6));
        assert!(!g.connect(4, 0, 3, 0), "no loops");
        let text = g.to_shader()?;
        let d = ShaderDecl::parse(&text).map_err(|e| e.to_string())?;
        assert_eq!(d.name, "Custom/New Graph");
        let names: Vec<&str> = d.properties.iter().map(|p| p.name.as_str()).collect();
        assert!(
            names.contains(&"base_map") && names.contains(&"base_color"),
            "{names:?}"
        );
        assert!(matches!(
            d.property("base_map").map(|p| &p.kind),
            Some(PropertyKind::Texture(_))
        ));
        assert!(text.contains("s.albedo = n4_0.rgb;"), "{text}");
        assert!(text.contains("vec4<f32>(3.0)"), "{text}");
        // Round trip through its file.
        let back = ShaderGraph::from_ron(&g.to_ron()?)?;
        assert_eq!(back, g);
        assert!(is_graph(&g.to_ron()?));
        Ok(())
    }

    #[test]
    fn stage_specific_nodes_say_so() {
        let mut g = ShaderGraph::post();
        g.nodes.push(node(3, NodeKind::Normal));
        assert!(g.connect(3, 0, 1, 0));
        assert!(g.to_shader().is_err_and(|e| e.contains("surface graphs")));
        let mut g = ShaderGraph::default();
        g.remove(1);
        assert!(g.node(1).is_some(), "the output stays");
    }
}
