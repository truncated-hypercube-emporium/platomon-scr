//! Convex-polyhedron signed distance functions.
//!
//! Every solid is an intersection of half-spaces: `sdf(p) = maxᵢ (p·n̂ᵢ − dᵢ)`,
//! normalised to circumradius 1. Centrally symmetric solids store one normal
//! per opposite-face pair and use `|p·n̂| − d`.
//!
//! The five Platonic solids are joined by seven Archimedean solids (built by
//! truncating or rectifying a Platonic solid) and the rhombic dodecahedron,
//! rhombic triacontahedron and rhombicuboctahedron. Vertices are not
//! hard-coded: they are recovered from the face planes, which is also how
//! the circumradius used for normalisation is found.

use glam::{Mat3A, Vec3A};

pub const PHI: f32 = std::f32::consts::GOLDEN_RATIO;
const INV_PHI: f32 = PHI - 1.0;
const INV_SQRT3: f32 = 0.577_350_26;
const SQRT2: f32 = std::f32::consts::SQRT_2;
/// Inradius of a dodecahedron / icosahedron with circumradius 1.
const R_IN_DI: f32 = 0.794_654_5;
/// cos of the angle between adjacent vertices (circumradius 1).
const COS_ADJ_CUBE: f32 = 1.0 / 3.0;
const COS_ADJ_OCTA: f32 = 0.0;
const COS_ADJ_DODECA: f32 = 0.745_356; // √5 / 3
const COS_ADJ_ICOSA: f32 = 0.447_213_6; // 1 / √5
/// Fraction of each edge removed at both ends so a truncated p-gon becomes a
/// regular 2p-gon: 1 / (2 + 2·sin(interior/2)).
const CUT_TRI: f32 = 1.0 / 3.0;
const CUT_SQUARE: f32 = 0.292_893_2; // 1 / (2 + √2)
const CUT_PENTA: f32 = 0.276_393_2; // 1 / (2 + 2·sin 54°)

pub const MAX_AXES: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SolidKind {
    Tetrahedron,
    Cube,
    Octahedron,
    Dodecahedron,
    Icosahedron,
    TruncatedTetrahedron,
    Cuboctahedron,
    TruncatedCube,
    TruncatedOctahedron,
    Rhombicuboctahedron,
    Icosidodecahedron,
    TruncatedIcosahedron,
    TruncatedDodecahedron,
    RhombicDodecahedron,
    RhombicTriacontahedron,
}

impl SolidKind {
    pub const ALL: [SolidKind; 15] = [
        SolidKind::Tetrahedron,
        SolidKind::Cube,
        SolidKind::Octahedron,
        SolidKind::Dodecahedron,
        SolidKind::Icosahedron,
        SolidKind::TruncatedTetrahedron,
        SolidKind::Cuboctahedron,
        SolidKind::TruncatedCube,
        SolidKind::TruncatedOctahedron,
        SolidKind::Rhombicuboctahedron,
        SolidKind::Icosidodecahedron,
        SolidKind::TruncatedIcosahedron,
        SolidKind::TruncatedDodecahedron,
        SolidKind::RhombicDodecahedron,
        SolidKind::RhombicTriacontahedron,
    ];

    pub fn id(self) -> &'static str {
        match self {
            SolidKind::Tetrahedron => "tetrahedron",
            SolidKind::Cube => "cube",
            SolidKind::Octahedron => "octahedron",
            SolidKind::Dodecahedron => "dodecahedron",
            SolidKind::Icosahedron => "icosahedron",
            SolidKind::TruncatedTetrahedron => "truncated-tetrahedron",
            SolidKind::Cuboctahedron => "cuboctahedron",
            SolidKind::TruncatedCube => "truncated-cube",
            SolidKind::TruncatedOctahedron => "truncated-octahedron",
            SolidKind::Rhombicuboctahedron => "rhombicuboctahedron",
            SolidKind::Icosidodecahedron => "icosidodecahedron",
            SolidKind::TruncatedIcosahedron => "truncated-icosahedron",
            SolidKind::TruncatedDodecahedron => "truncated-dodecahedron",
            SolidKind::RhombicDodecahedron => "rhombic-dodecahedron",
            SolidKind::RhombicTriacontahedron => "rhombic-triacontahedron",
        }
    }

    pub fn from_id(s: &str) -> Option<Self> {
        let s = s.trim().to_ascii_lowercase().replace('_', "-");
        Self::ALL.into_iter().find(|k| k.id() == s)
    }

    /// Expected (faces, vertices).
    /// How complex the solid is: its edge count (faces + vertices − 2), the
    /// face count breaking ties. Orders solids simple to complex.
    pub fn complexity(self) -> f32 {
        let (f, v) = self.counts();
        (f + v - 2) as f32 * (1.0 + f as f32 / 1000.0)
    }

    pub fn counts(self) -> (usize, usize) {
        match self {
            SolidKind::Tetrahedron => (4, 4),
            SolidKind::Cube => (6, 8),
            SolidKind::Octahedron => (8, 6),
            SolidKind::Dodecahedron => (12, 20),
            SolidKind::Icosahedron => (20, 12),
            SolidKind::TruncatedTetrahedron => (8, 12),
            SolidKind::Cuboctahedron => (14, 12),
            SolidKind::TruncatedCube => (14, 24),
            SolidKind::TruncatedOctahedron => (14, 24),
            SolidKind::Rhombicuboctahedron => (26, 24),
            SolidKind::Icosidodecahedron => (32, 30),
            SolidKind::TruncatedIcosahedron => (32, 60),
            SolidKind::TruncatedDodecahedron => (32, 60),
            SolidKind::RhombicDodecahedron => (12, 14),
            SolidKind::RhombicTriacontahedron => (30, 32),
        }
    }

    /// Platonic or Archimedean: every vertex lies on the circumsphere.
    pub fn vertex_uniform(self) -> bool {
        !matches!(self, SolidKind::RhombicDodecahedron | SolidKind::RhombicTriacontahedron)
    }

    /// The solids the shape drop-downs offer: all but the truncated ones,
    /// which are their parent at a truncation factor ([`Self::truncation_of`]).
    pub fn listed() -> impl Iterator<Item = SolidKind> {
        Self::ALL.into_iter().filter(|k| k.truncation_of().is_none())
    }

    /// A truncated solid as its parent and the truncation factor that makes
    /// it ([`Polyhedron::set_truncation`]): the truncated cube is a cube at
    /// 2·(1 / (2 + √2)).
    pub fn truncation_of(self) -> Option<(SolidKind, f32)> {
        match self {
            SolidKind::TruncatedTetrahedron => Some((SolidKind::Tetrahedron, 2.0 * CUT_TRI)),
            SolidKind::TruncatedCube => Some((SolidKind::Cube, 2.0 * CUT_SQUARE)),
            SolidKind::TruncatedOctahedron => Some((SolidKind::Octahedron, 2.0 * CUT_TRI)),
            SolidKind::TruncatedIcosahedron => Some((SolidKind::Icosahedron, 2.0 * CUT_TRI)),
            SolidKind::TruncatedDodecahedron => Some((SolidKind::Dodecahedron, 2.0 * CUT_PENTA)),
            _ => None,
        }
    }
}

fn v(x: f32, y: f32, z: f32) -> Vec3A {
    Vec3A::new(x, y, z).normalize()
}

/// Cyclic permutations (x,y,z), (z,x,y), (y,z,x).
fn cyclic(a: f32, b: f32, c: f32) -> [Vec3A; 3] {
    [v(a, b, c), v(c, a, b), v(b, c, a)]
}

/// Tetrahedron face normals.
fn set_t() -> Vec<Vec3A> {
    vec![v(1., 1., 1.), v(1., -1., -1.), v(-1., 1., -1.), v(-1., -1., 1.)]
}
/// Cube face normals (= octahedron vertex directions).
fn set_c() -> Vec<Vec3A> {
    vec![Vec3A::X, Vec3A::Y, Vec3A::Z]
}
/// Octahedron face normals (= cube vertex directions), one per ± pair.
fn set_o() -> Vec<Vec3A> {
    vec![v(1., 1., 1.), v(1., 1., -1.), v(1., -1., 1.), v(-1., 1., 1.)]
}
/// (1,1,0)-type directions (cube edge midpoints), one per ± pair.
fn set_e() -> Vec<Vec3A> {
    vec![v(1., 1., 0.), v(1., -1., 0.), v(1., 0., 1.), v(1., 0., -1.), v(0., 1., 1.), v(0., 1., -1.)]
}
/// Dodecahedron face normals (= icosahedron vertex directions).
fn set_d() -> Vec<Vec3A> {
    let mut s = cyclic(0., 1., PHI).to_vec();
    s.extend(cyclic(0., -1., PHI));
    s
}
/// Icosahedron face normals (= dodecahedron vertex directions).
fn set_i() -> Vec<Vec3A> {
    let mut s = set_o();
    s.extend(cyclic(0., PHI, INV_PHI));
    s.extend(cyclic(0., -PHI, INV_PHI));
    s
}
/// Rhombic triacontahedron face normals (= icosahedron edge midpoints).
fn set_rt() -> Vec<Vec3A> {
    let mut s = set_c();
    for (sa, sb, sc) in [(1., 1., 1.), (1., 1., -1.), (1., -1., 1.), (-1., 1., 1.)] {
        s.extend(cyclic(sa * PHI, sb * 1.0, sc * INV_PHI));
    }
    s
}

/// Face planes before normalisation: (normals, offsets, centrally symmetric).
fn planes(kind: SolidKind) -> (Vec<Vec3A>, Vec<f32>, bool) {
    let mut n: Vec<Vec3A> = Vec::new();
    let mut d: Vec<f32> = Vec::new();
    let mut add = |set: Vec<Vec3A>, off: f32| {
        d.extend(std::iter::repeat_n(off, set.len()));
        n.extend(set);
    };
    // Truncating/rectifying a solid with circumradius 1 adds planes along its
    // vertex directions at 1 + f·(cos_adj − 1), f = fraction of edge cut.
    let cut = |cos_adj: f32, f: f32| 1.0 + f * (cos_adj - 1.0);
    let sym = match kind {
        SolidKind::Tetrahedron => {
            add(set_t(), 1.0 / 3.0);
            false
        }
        SolidKind::Cube => {
            add(set_c(), INV_SQRT3);
            true
        }
        SolidKind::Octahedron => {
            add(set_o(), INV_SQRT3);
            true
        }
        SolidKind::Dodecahedron => {
            add(set_d(), R_IN_DI);
            true
        }
        SolidKind::Icosahedron => {
            add(set_i(), R_IN_DI);
            true
        }
        SolidKind::TruncatedTetrahedron => {
            add(set_t(), 1.0 / 3.0);
            add(set_t().into_iter().map(|a| -a).collect(), cut(-1.0 / 3.0, CUT_TRI));
            false
        }
        SolidKind::Cuboctahedron => {
            add(set_c(), INV_SQRT3);
            add(set_o(), cut(COS_ADJ_CUBE, 0.5));
            true
        }
        SolidKind::TruncatedCube => {
            add(set_c(), INV_SQRT3);
            add(set_o(), cut(COS_ADJ_CUBE, CUT_SQUARE));
            true
        }
        SolidKind::TruncatedOctahedron => {
            add(set_o(), INV_SQRT3);
            add(set_c(), cut(COS_ADJ_OCTA, CUT_TRI));
            true
        }
        SolidKind::Rhombicuboctahedron => {
            // vertices: all permutations of (±1, ±1, ±(1+√2))
            add(set_c(), 1.0 + SQRT2);
            add(set_o(), (3.0 + SQRT2) * INV_SQRT3);
            add(set_e(), (2.0 + SQRT2) / SQRT2);
            true
        }
        SolidKind::Icosidodecahedron => {
            add(set_d(), R_IN_DI);
            add(set_i(), cut(COS_ADJ_DODECA, 0.5));
            true
        }
        SolidKind::TruncatedIcosahedron => {
            add(set_i(), R_IN_DI);
            add(set_d(), cut(COS_ADJ_ICOSA, CUT_TRI));
            true
        }
        SolidKind::TruncatedDodecahedron => {
            add(set_d(), R_IN_DI);
            add(set_i(), cut(COS_ADJ_DODECA, CUT_PENTA));
            true
        }
        SolidKind::RhombicDodecahedron => {
            add(set_e(), 1.0);
            true
        }
        SolidKind::RhombicTriacontahedron => {
            add(set_rt(), 1.0);
            true
        }
    };
    (n, d, sym)
}

/// All planes, with the negated twin of each symmetric axis.
fn full_planes(n: &[Vec3A], d: &[f32], sym: bool) -> Vec<(Vec3A, f32)> {
    let mut out: Vec<(Vec3A, f32)> = n.iter().copied().zip(d.iter().copied()).collect();
    if sym {
        out.extend(n.iter().zip(d).map(|(a, o)| (-*a, *o)));
    }
    out
}

/// Vertices of the convex region `p·nᵢ ≤ dᵢ` (intersection of plane triples).
fn enumerate_vertices(pl: &[(Vec3A, f32)]) -> Vec<Vec3A> {
    let scale = pl.iter().map(|p| p.1.abs()).fold(0.0f32, f32::max).max(1e-6);
    let tol = 1e-4 * scale;
    let mut out: Vec<Vec3A> = Vec::new();
    for i in 0..pl.len() {
        for j in i + 1..pl.len() {
            for k in j + 1..pl.len() {
                let (a, b, c) = (pl[i], pl[j], pl[k]);
                let bc = b.0.cross(c.0);
                let det = a.0.dot(bc);
                if det.abs() < 1e-5 {
                    continue;
                }
                let x = (bc * a.1 + c.0.cross(a.0) * b.1 + a.0.cross(b.0) * c.1) / det;
                if pl.iter().all(|(n, o)| x.dot(*n) <= o + tol) && !out.iter().any(|q| (*q - x).length() < 10.0 * tol)
                {
                    out.push(x);
                }
            }
        }
    }
    out
}

/// Curvature range: -10 (faces dished in, edges pinched: hyperboloid-like)
/// to +10 (the circumsphere); 0 = the flat-faced solid.
pub const CURVATURE_RANGE: (f32, f32) = (-10.0, 10.0);
/// Below this |curvature| a solid is drawn flat (a dish that shallow is
/// a sphere too large for f32 to carve cleanly).
const CURVATURE_FLAT: f32 = 0.05;
/// At curvature -10 a face's dish is this share of its plane's distance
/// from the centre deep (under 1, so the centre stays solid)...
const DISH_DEPTH: f32 = 0.6;
/// ...but no deeper than this share of the face's corner radius (so a small
/// face's dish stays shallower than a hemisphere and never overhangs).
const DISH_MAX_RHO: f32 = 0.8;

/// A face's dish depth at `t` (0..=1 of the way to curvature -10), for its
/// plane offset `o` and corner radius `rho`.
fn dish_depth(t: f32, o: f32, rho: f32) -> f32 {
    t * (DISH_DEPTH * o).min(DISH_MAX_RHO * rho)
}

/// Every dish passes through its face's corners, so deep dishes leave the
/// vertices as points and filaments of no width that a marcher only catches
/// now and then (sparkles out at the circumsphere). A sphere this much
/// smaller than the circumsphere at curvature -10 (in proportion above it)
/// cuts them off, and the solid is scaled back up by as much, so tips that
/// reach the sphere reach the circumsphere again.
const TIP_CUT: f32 = 0.15;

/// Truncation factor range: 0 = the solid itself, 1 = every vertex cut down
/// to its edges' midpoints (rectified: a cube becomes a cuboctahedron).
pub const TRUNCATION_RANGE: (f32, f32) = (0.0, 1.0);
/// Below this a solid is drawn untruncated.
const TRUNCATION_NONE: f32 = 0.005;
/// Most vertex-cut axes (the truncated icosahedron's 60 vertices, in pairs).
pub const MAX_CUTS: usize = 32;
/// Most pieces an exploding solid breaks into: one per face, vertex cuts
/// included, both members of symmetric pairs.
pub const MAX_PIECES: usize = 2 * (MAX_AXES + MAX_CUTS);
const _: () = assert!(MAX_PIECES <= 128, "a bit per piece in a u128");
/// Furthest an exploding solid's pieces can fly: twice its diameter, in
/// circumradii (the Expansion radius slider's top).
pub const BURST_MAX: f32 = 4.0;
/// How far they fly at full size unless set otherwise: 0.75 of its
/// diameter, in circumradii.
pub const BURST_DEFAULT: f32 = 1.5;
/// An exploding solid is hollow: its faces are flat (or bulged, or dished)
/// polygon plates this thick (circumradii), so only they fly out (src/gpu/frame.wgsl: SHELL).
pub const SHELL: f32 = 0.08;

/// A solid's vertices as truncation cuts them (circumradius 1): one cut
/// axis per vertex (per opposite pair when centrally symmetric), how far
/// along it the vertex is and its nearest edge midpoint (where truncation 1
/// cuts), and the edges, whose surviving middles give the circumradius.
struct Cuts {
    axes: Vec<Vec3A>,
    /// Vertex distance, nearest-midpoint distance, along each axis.
    reach: Vec<(f32, f32)>,
    /// Each edge's ends and their cut axes.
    edges: Vec<(Vec3A, Vec3A, usize, usize)>,
}

fn cuts_of(kind: SolidKind) -> Cuts {
    let (normals, offsets, symmetric) = planes(kind);
    let pl = full_planes(&normals, &offsets, symmetric);
    let raw = enumerate_vertices(&pl);
    let circum = raw.iter().map(|p| p.length()).fold(0.0f32, f32::max).max(1e-6);
    let verts: Vec<Vec3A> = raw.iter().map(|v| *v / circum).collect();
    let pl: Vec<(Vec3A, f32)> = pl.iter().map(|(n, o)| (*n, o / circum)).collect();
    let on: Vec<Vec<usize>> =
        verts.iter().map(|v| (0..pl.len()).filter(|&f| (v.dot(pl[f].0) - pl[f].1).abs() < 1e-3).collect()).collect();
    let mut pairs = Vec::new();
    for a in 0..verts.len() {
        for b in a + 1..verts.len() {
            if on[a].iter().filter(|f| on[b].contains(f)).count() >= 2 {
                pairs.push((a, b));
            }
        }
    }
    // one axis per vertex, or per ± pair
    let mut axes: Vec<Vec3A> = Vec::new();
    let mut axis_of = vec![0usize; verts.len()];
    for (i, v) in verts.iter().enumerate() {
        let d = v.normalize();
        match axes.iter().position(|a| symmetric && (*a + d).length() < 1e-4) {
            Some(k) => axis_of[i] = k,
            None => {
                axis_of[i] = axes.len();
                axes.push(d);
            }
        }
    }
    let mut reach = vec![(0.0f32, f32::MIN); axes.len()];
    for &(a, b) in &pairs {
        for (v, w) in [(a, b), (b, a)] {
            let (k, vv) = (axis_of[v], verts[v]);
            let r = vv.length();
            // the edge's midpoint, along the vertex's axis
            let m = (r * r + vv.dot(verts[w])) / (2.0 * r);
            reach[k] = (r, reach[k].1.max(m));
        }
    }
    let edges = pairs.iter().map(|&(a, b)| (verts[a], verts[b], axis_of[a], axis_of[b])).collect();
    assert!(axes.len() <= MAX_CUTS, "{kind:?}: too many vertices to truncate");
    Cuts { axes, reach, edges }
}

/// Every solid's [`Cuts`], made once.
fn cuts(kind: SolidKind) -> &'static Cuts {
    static ALL: std::sync::OnceLock<Vec<Cuts>> = std::sync::OnceLock::new();
    let all = ALL.get_or_init(|| SolidKind::ALL.into_iter().map(cuts_of).collect());
    &all[SolidKind::ALL.iter().position(|k| *k == kind).unwrap_or(0)]
}

#[derive(Debug, Clone, Copy)]
pub struct Polyhedron {
    kind: SolidKind,
    axes: [Vec3A; MAX_AXES],
    offs: [f32; MAX_AXES],
    n: usize,
    symmetric: bool,
    inradius: f32,
    /// Each axis's face circumradius: from the face's centre to its corners.
    rho: [f32; MAX_AXES],
    /// The face offsets and corner radii untruncated.
    base_offs: [f32; MAX_AXES],
    base_rho: [f32; MAX_AXES],
    /// Curvature / 10, -1..=1 (0 = flat).
    curve: f32,
    /// Concave: each face's dish, a sphere (its centre's distance along
    /// the axis, its radius) that passes through the face's corners.
    dish: [(f32, f32); MAX_AXES],
    /// Truncation factor, [`TRUNCATION_RANGE`] (0 = none).
    trunc: f32,
    /// Truncated: the vertex cuts (`n_cut` of them; none untruncated).
    cut_axes: [Vec3A; MAX_CUTS],
    cut_offs: [f32; MAX_CUTS],
    n_cut: usize,
    /// Exploding: how far each face's piece has flown out along its normal,
    /// circumradii (0 = whole), and the pieces: each face's normal over its
    /// offset (the faces' cones from the centre part the solid into them).
    burst: f32,
    pieces: [Vec3A; MAX_PIECES],
    n_pieces: usize,
    /// Each piece's unit normal, and a ball holding it before it flies: its
    /// centre's distance along the normal and its radius ([`plate_ball`]).
    piece_n: [Vec3A; MAX_PIECES],
    piece_ball: [(f32, f32); MAX_PIECES],
    /// Each piece's face offset, its face axis (for its dish; `u8::MAX`:
    /// a vertex cut, none), its dish (centre distance, radius; radius 0:
    /// none) and the cosine of its cone's widest angle (to its polygon's
    /// corners, and [`CONE_MARGIN`]).
    piece_o: [f32; MAX_PIECES],
    piece_axis: [u8; MAX_PIECES],
    piece_dish: [(f32, f32); MAX_PIECES],
    piece_cos: [f32; MAX_PIECES],
    /// Which face (of [`Self::face_planes`]) each piece is: they are kept in
    /// groups facing the same way, each group a run of them in a ball
    /// holding theirs where they have flown to (centre, radius).
    piece_face: [u8; MAX_PIECES],
    groups: [(u8, u8); MAX_GROUPS],
    n_groups: usize,
    group_ball: [(Vec3A, f32); MAX_GROUPS],
    /// Each piece's cone's sides: unit normals of the planes through the
    /// centre between it and each neighbouring face (`cone_at[f]`: where
    /// its run starts in `cone`, and how long it is).
    cone: [Vec3A; MAX_CONE],
    cone_at: [(u16, u16); MAX_PIECES],
    /// Every other piece's face is a side (they didn't fit, or are all
    /// neighbours anyway).
    cone_all: bool,
    /// Which face each cone side is the plane to.
    cone_g: [u8; MAX_CONE],
    /// The truncation the cones were last measured at (NaN: not yet): they
    /// are measured again once it moves [`RESAMPLE_TRUNC`] from there.
    sampled_trunc: f32,
}

/// How far the truncation may move before the pieces' cones are measured
/// again (their balls' margin covers the drift; their sides keep the same
/// neighbours and follow the faces exactly).
const RESAMPLE_TRUNC: f32 = 0.02;

/// Most cone sides kept for all the pieces together.
pub const MAX_CONE: usize = 640;

/// Most groups of pieces (facing the same way) an exploding solid's are
/// culled in: so few pieces need none.
pub const MAX_GROUPS: usize = 12;

/// The directions pieces are grouped by: the icosahedron's vertices for
/// many of them, the axes for some, one group for a few.
fn group_seeds(n: usize) -> Vec<Vec3A> {
    if n >= 24 {
        let mut s = Vec::with_capacity(12);
        for a in [-1.0, 1.0] {
            for b in [-PHI, PHI] {
                s.extend(cyclic(0.0, a, b).map(|v| v.normalize()));
            }
        }
        s
    } else if n >= 10 {
        vec![Vec3A::X, Vec3A::NEG_X, Vec3A::Y, Vec3A::NEG_Y, Vec3A::Z, Vec3A::NEG_Z]
    } else {
        vec![Vec3A::Z]
    }
}

/// Directions sampled to find each piece's neighbours.
const CONE_SAMPLES: usize = 2048;
/// The angle added to each cone's widest (to its polygon's corners,
/// exact) for the truncation's drift before they are found again.
const CONE_MARGIN: f32 = 0.05;
/// A face counts as a cone's neighbour if it comes this close (a share of
/// the largest w . x) to winning a sampled direction of the cone: every
/// face that borders it, however small, and a few more (then dropped: only
/// the polygon's own edges are kept).
const NEIGHBOUR_SLACK: f32 = 0.15;

/// The smallest ball (centre `h` along the axis, radius) holding the
/// points `(along the axis, away from it)` of a region turned about the
/// axis (its corners: the farthest of it from any point on the axis).
pub fn plate_ball(corners: &[(f32, f32)]) -> (f32, f32) {
    let lo = corners.iter().map(|c| c.0).fold(f32::INFINITY, f32::min).min(1.0);
    let hi = corners.iter().map(|c| c.0).fold(f32::NEG_INFINITY, f32::max).max(lo);
    (0..=64)
        .map(|k| {
            let h = lo + (hi - lo) * k as f32 / 64.0;
            let r = corners.iter().map(|&(x, y)| ((x - h) * (x - h) + y * y).sqrt()).fold(0.0f32, f32::max);
            // (a hair over, for rounding)
            (h, r * 1.0001 + 1e-5)
        })
        .fold((0.0, f32::INFINITY), |a, b| if b.1 < a.1 { b } else { a })
}

impl Polyhedron {
    pub fn new(kind: SolidKind) -> Self {
        let (normals, offsets, symmetric) = planes(kind);
        assert!(normals.len() <= MAX_AXES, "{kind:?}: too many axes");
        let verts = enumerate_vertices(&full_planes(&normals, &offsets, symmetric));
        let circum = verts.iter().map(|p| p.length()).fold(0.0f32, f32::max).max(1e-6);
        let mut axes = [Vec3A::ZERO; MAX_AXES];
        let mut offs = [0.0f32; MAX_AXES];
        axes[..normals.len()].copy_from_slice(&normals);
        for (o, d) in offs.iter_mut().zip(&offsets) {
            *o = d / circum;
        }
        let n = normals.len();
        let inradius = offs[..n].iter().copied().fold(f32::INFINITY, f32::min);
        let mut rho = [0.0f32; MAX_AXES];
        for k in 0..n {
            let (a, o) = (axes[k], offs[k]);
            rho[k] = verts
                .iter()
                .map(|v| *v / circum)
                .filter(|v| (v.dot(a) - o).abs() < 1e-3)
                .map(|v| (v - a * o).length())
                .fold(0.0f32, f32::max);
        }
        Self {
            kind,
            axes,
            offs,
            n,
            symmetric,
            inradius,
            rho,
            base_offs: offs,
            base_rho: rho,
            curve: 0.0,
            dish: [(0.0, 0.0); MAX_AXES],
            trunc: 0.0,
            cut_axes: [Vec3A::ZERO; MAX_CUTS],
            cut_offs: [0.0; MAX_CUTS],
            n_cut: 0,
            burst: 0.0,
            pieces: [Vec3A::ZERO; MAX_PIECES],
            n_pieces: 0,
            piece_n: [Vec3A::ZERO; MAX_PIECES],
            piece_ball: [(0.0, 1.0); MAX_PIECES],
            piece_o: [1.0; MAX_PIECES],
            piece_axis: [u8::MAX; MAX_PIECES],
            piece_dish: [(0.0, 0.0); MAX_PIECES],
            piece_cos: [0.0; MAX_PIECES],
            piece_face: [0; MAX_PIECES],
            groups: [(0, 0); MAX_GROUPS],
            n_groups: 0,
            group_ball: [(Vec3A::ZERO, 0.0); MAX_GROUPS],
            cone: [Vec3A::ZERO; MAX_CONE],
            cone_at: [(0, 0); MAX_PIECES],
            cone_all: true,
            cone_g: [0; MAX_CONE],
            sampled_trunc: f32::NAN,
        }
    }

    /// The solid exploded `b` circumradii ([`Self::set_burst`]).
    pub fn with_burst(mut self, b: f32) -> Self {
        self.set_burst(b);
        self
    }

    /// Explode the solid: each face's piece (the solid within the face's
    /// cone from the centre) flies `b` circumradii out along the face's
    /// normal, 0 (whole) to [`BURST_MAX`].
    pub fn set_burst(&mut self, b: f32) {
        let b = if b.is_finite() { b.clamp(0.0, BURST_MAX) } else { 0.0 };
        let was = self.burst;
        self.burst = if b < 1e-4 { 0.0 } else { b };
        // (the pieces don't depend on how far they have flown: only made
        // when it starts or stops exploding, or the truncation changes)
        if (was == 0.0) != (self.burst == 0.0) {
            self.sampled_trunc = f32::NAN;
            self.refresh_pieces();
        } else if was != self.burst {
            self.refresh_group_balls();
        }
    }

    /// How far the pieces have flown, circumradii (0 = whole).
    pub fn burst(&self) -> f32 {
        self.burst
    }

    /// The furthest the solid reaches from its centre, circumradii: 1,
    /// more while it explodes.
    pub fn reach(&self) -> f32 {
        1.0 + self.burst
    }

    /// The pieces' face normals over their offsets, for the GPU (none
    /// while whole).
    pub fn pieces(&self) -> &[Vec3A] {
        &self.pieces[..self.n_pieces]
    }

    /// The pieces' balls (centre along the normal, radius), for the GPU.
    pub fn piece_balls(&self) -> &[(f32, f32)] {
        &self.piece_ball[..self.n_pieces]
    }

    /// The pieces' cone sides (unit normals; each piece's run start and
    /// length), for the GPU.
    pub fn cone_sides(&self) -> (&[Vec3A], &[(u16, u16)]) {
        let used = self.cone_at[..self.n_pieces].iter().map(|&(s, l)| (s + l) as usize).max().unwrap_or(0);
        (&self.cone[..used], &self.cone_at[..self.n_pieces])
    }

    /// Every other piece's face is a side of each cone (no neighbour lists).
    pub fn cone_all(&self) -> bool {
        self.cone_all
    }

    /// The pieces' groups (balls: centre, radius; runs: start, length),
    /// for the GPU.
    pub fn piece_groups(&self) -> impl Iterator<Item = ((Vec3A, f32), (u8, u8))> + '_ {
        self.group_ball[..self.n_groups].iter().copied().zip(self.groups[..self.n_groups].iter().copied())
    }

    /// The pieces' plates, for the GPU: each face's offset and dish
    /// (centre distance, radius; radius 0: none).
    pub fn piece_plates(&self) -> impl Iterator<Item = (f32, (f32, f32))> + '_ {
        (0..self.n_pieces).map(|f| (self.piece_o[f], self.piece_dish[f]))
    }

    fn refresh_pieces(&mut self) {
        if self.burst == 0.0 {
            self.n_pieces = 0;
            return;
        }
        let faces = self.face_planes();
        let n = faces.len().min(MAX_PIECES);
        let same = n == self.n_pieces && (self.trunc - self.sampled_trunc).abs() <= RESAMPLE_TRUNC;
        if !same {
            // the groups: each piece with the seed it faces most
            let seeds = group_seeds(n);
            let mut order: Vec<(usize, usize)> = (0..n)
                .map(|k| {
                    let d = faces[k].0;
                    let g = (0..seeds.len()).fold(0, |b, g| if seeds[g].dot(d) > seeds[b].dot(d) { g } else { b });
                    (g, k)
                })
                .collect();
            order.sort_unstable();
            self.n_groups = 0;
            for (slot, &(g, k)) in order.iter().enumerate() {
                self.piece_face[slot] = k as u8;
                if slot == 0 || order[slot - 1].0 != g {
                    self.groups[self.n_groups] = (slot as u8, 0);
                    self.n_groups += 1;
                }
                self.groups[self.n_groups - 1].1 += 1;
            }
        }
        self.n_pieces = n;
        // (face_planes: the axes, their twins, then the cuts and theirs)
        let n_axes = if self.symmetric { 2 * self.n } else { self.n };
        for slot in 0..n {
            let k = self.piece_face[slot] as usize;
            let (nf, d) = faces[k];
            self.pieces[slot] = nf / d.max(1e-4);
            self.piece_n[slot] = nf.normalize_or_zero();
            self.piece_o[slot] = d;
            self.piece_axis[slot] = if k < n_axes { (k % self.n) as u8 } else { u8::MAX };
        }
        if same {
            // (the same neighbours' planes, where the faces are now)
            if !self.cone_all {
                for f in 0..n {
                    let (s, l) = self.cone_at[f];
                    for c in s as usize..(s + l) as usize {
                        self.cone[c] = (self.pieces[self.cone_g[c] as usize] - self.pieces[f]).normalize_or_zero();
                    }
                }
            }
            self.refresh_balls();
            return;
        }
        self.sampled_trunc = self.trunc;
        // each piece's neighbours: the faces that come close to winning
        // (largest w . x) a sampled direction it wins (a bit set per piece)
        let mut near = [[0u64; MAX_PIECES.div_ceil(64)]; MAX_PIECES];
        let ws = &self.pieces[..n];
        let slack = NEIGHBOUR_SLACK * ws.iter().map(|w| w.length()).fold(0.0f32, f32::max);
        for i in 0..CONE_SAMPLES {
            // (a Fibonacci sphere: evenly spread)
            let z = 1.0 - (2.0 * i as f32 + 1.0) / CONE_SAMPLES as f32;
            let r = (1.0 - z * z).max(0.0).sqrt();
            let a = i as f32 * 2.399_963;
            let x = Vec3A::new(r * a.cos(), r * a.sin(), z);
            let mut f = 0;
            for g in 1..n {
                if ws[g].dot(x) > ws[f].dot(x) {
                    f = g;
                }
            }
            let top = ws[f].dot(x);
            for g in 0..n {
                if g != f && ws[g].dot(x) >= top - slack {
                    near[f][g / 64] |= 1 << (g % 64);
                    near[g][f / 64] |= 1 << (f % 64);
                }
            }
        }
        // each cone's sides: of those, only the polygon's own edges (the
        // planes that meet another at a corner of the cone), and its widest
        // angle, to the corners
        let mut sides: Vec<(usize, Vec3A)> = Vec::with_capacity(32);
        let mut keep: Vec<bool> = Vec::with_capacity(32);
        let mut used = 0;
        let mut fits = true;
        for f in 0..n {
            sides.clear();
            for g in 0..n {
                if near[f][g / 64] & (1 << (g % 64)) != 0 {
                    sides.push((g, (ws[g] - ws[f]).normalize_or_zero()));
                }
            }
            keep.clear();
            keep.resize(sides.len(), false);
            let nf = self.piece_n[f];
            let mut cos = 1.0f32;
            for i in 0..sides.len() {
                for j in i + 1..sides.len() {
                    let c = sides[i].1.cross(sides[j].1);
                    if c.length_squared() < 1e-10 {
                        continue;
                    }
                    let c = c.normalize();
                    let ray = if c.dot(nf) < 0.0 { -c } else { c };
                    if sides.iter().all(|&(_, a)| a.dot(ray) <= 1e-4) {
                        keep[i] = true;
                        keep[j] = true;
                        cos = cos.min(ray.dot(nf));
                    }
                }
            }
            if !keep.contains(&true) {
                // (no corners found: every candidate, and the half space)
                keep.fill(true);
                cos = -1.0;
            }
            let t = cos.clamp(-1.0, 1.0).acos() + CONE_MARGIN;
            self.piece_cos[f] = t.min(std::f32::consts::PI).cos();
            let start = used;
            for (&(g, a), _) in sides.iter().zip(&keep).filter(|(_, k)| **k) {
                if used == MAX_CONE {
                    fits = false;
                    break;
                }
                self.cone[used] = a;
                self.cone_g[used] = g as u8;
                used += 1;
            }
            self.cone_at[f] = (start as u16, (used - start) as u16);
        }
        // (every other face as a side if they don't all fit)
        self.cone_all = !fits;
        if self.cone_all {
            self.cone_at[..n].fill((0, 0));
        }
        self.refresh_balls();
    }

    /// Each piece's dish and ball (they follow the curvature too): the
    /// plate sits in its cone, inside the unit sphere, between its face's
    /// plane and a shell's depth under it (or under its bulge or dish).
    fn refresh_balls(&mut self) {
        let c = self.curve;
        let tip = self.tip_radius();
        for f in 0..self.n_pieces {
            let o = self.piece_o[f];
            let k = self.piece_axis[f] as usize;
            self.piece_dish[f] = if c < 0.0 && k < self.n { self.dish[k] } else { (0.0, 0.0) };
            let cos_t = self.piece_cos[f];
            let sin_t = (1.0 - cos_t * cos_t).max(0.0).sqrt();
            let mut corners = [(0.0f32, 0.0f32); 5];
            let mut m = 0;
            if c == 0.0 {
                // (the slab between the plane and a shell under it, in the
                // cone and the sphere)
                for x in [o - SHELL, o] {
                    let side = if cos_t > 1e-3 { x * sin_t / cos_t } else { f32::INFINITY };
                    corners[m] = (x, 0.0);
                    corners[m + 1] = (x, side.min((1.0 - x * x).max(0.0).sqrt()));
                    m += 2;
                }
                if cos_t > o - SHELL && cos_t < o {
                    corners[m] = (cos_t, sin_t);
                    m += 1;
                }
            } else {
                // (the shell between the sphere and the deepest the plate
                // goes: the plane's bound under a bulge, or the dish's, the
                // plane's or the tip sphere's, scaled back)
                let r0 = if c > 0.0 {
                    (1.0 - c) * o + c - SHELL
                } else {
                    let (cd, r) = self.piece_dish[f];
                    let floor = if r > 0.0 { o.min(cd - r) } else { o };
                    (floor / tip).min(1.0) - SHELL
                };
                let r0 = r0.max(0.0);
                corners = [(r0, 0.0), (r0 * cos_t, r0 * sin_t), (1.0, 0.0), (cos_t, sin_t), (1.0, 0.0)];
                m = 4;
            }
            self.piece_ball[f] = plate_ball(&corners[..m]);
        }
        self.refresh_group_balls();
    }

    /// Each group's ball, holding its pieces' where they have flown to.
    fn refresh_group_balls(&mut self) {
        for g in 0..self.n_groups {
            let (s, l) = self.groups[g];
            let run = s as usize..(s + l) as usize;
            let at = |f: usize| self.piece_n[f] * (self.piece_ball[f].0 + self.burst);
            let c = run.clone().map(at).sum::<Vec3A>() / l.max(1) as f32;
            let r = run.map(|f| (at(f) - c).length() + self.piece_ball[f].1).fold(0.0f32, f32::max);
            self.group_ball[g] = (c, r * 1.0001 + 1e-5);
        }
    }

    /// Piece `f`'s distance at `p` (exploded), or anything at least
    /// `best` once it is sure to be no nearer.
    #[inline(always)]
    fn piece(&self, f: usize, p: Vec3A, best: f32) -> f32 {
        self.piece_sides(f, p, best, self.cone_all)
    }

    /// [`Self::piece`], with every other face as a side of its cone or only
    /// the polygon's edges (the same cone).
    #[inline(always)]
    fn piece_sides(&self, f: usize, p: Vec3A, best: f32, all: bool) -> f32 {
        let nf = self.piece_n[f];
        let q = p - nf * self.burst;
        // its cone's sides first (each a plane through the centre: exact)
        let mut d = f32::NEG_INFINITY;
        if all {
            let wf = self.pieces[f];
            for (g, &wg) in self.pieces[..self.n_pieces].iter().enumerate() {
                if g != f {
                    let a = wg - wf;
                    d = d.max(q.dot(a) / a.length().max(1e-6));
                }
            }
        } else {
            let (s, l) = self.cone_at[f];
            for a in &self.cone[s as usize..(s + l) as usize] {
                d = d.max(q.dot(*a));
            }
        }
        if d >= best {
            return d;
        }
        // then the plate: its face alone (flat, bulged or dished) and a
        // shell's depth under it
        let o = self.piece_o[f];
        let e = if self.curve == 0.0 {
            q.dot(nf) - o
        } else if self.curve > 0.0 {
            let flat = q.dot(nf) - o;
            flat + self.curve * (q.length() - 1.0 - flat)
        } else {
            let tip = self.tip_radius();
            let p = q * tip;
            let pp = p.length_squared();
            let x = p.dot(nf);
            let mut m = (x - o).max(pp.sqrt() - tip);
            let (cd, r) = self.piece_dish[f];
            if r > 0.0 {
                let dx = x - cd;
                m = m.max(r - ((pp - x * x).max(0.0) + dx * dx).sqrt());
            }
            m / tip
        };
        d.max(e.max(-e - SHELL))
    }

    /// The solid with curvature `c` ([`CURVATURE_RANGE`]): positive bulges
    /// the faces out toward the circumsphere (a sphere at +10), negative
    /// carves a dish into each face through its corners, pinching the edges.
    pub fn with_curvature(mut self, c: f32) -> Self {
        self.set_curvature(c);
        self
    }

    pub fn set_curvature(&mut self, c: f32) {
        let c = if c.is_finite() { c.clamp(CURVATURE_RANGE.0, CURVATURE_RANGE.1) } else { 0.0 };
        let c = if c.abs() < CURVATURE_FLAT { 0.0 } else { c };
        if c == self.curvature() {
            return;
        }
        self.curve = c / CURVATURE_RANGE.1;
        self.refresh_dishes();
        self.refresh_balls();
    }

    fn refresh_dishes(&mut self) {
        if self.curve < 0.0 {
            for k in 0..self.n {
                let (o, rho) = (self.offs[k], self.rho[k]);
                let s = dish_depth(-self.curve, o, rho);
                let r = (rho * rho + s * s) / (2.0 * s);
                self.dish[k] = (o - s + r, r);
            }
        }
    }

    /// Concave: the radius of the sphere that cuts off the vertex points
    /// ([`TIP_CUT`]), which [`Polyhedron::eval`] scales back out to 1; 1
    /// otherwise.
    pub fn tip_radius(&self) -> f32 {
        if self.curve < 0.0 {
            1.0 + TIP_CUT * self.curve
        } else {
            1.0
        }
    }

    /// Curvature, [`CURVATURE_RANGE`].
    pub fn curvature(&self) -> f32 {
        self.curve * CURVATURE_RANGE.1
    }

    /// The solid with truncation factor `t` ([`Self::set_truncation`]).
    pub fn with_truncation(mut self, t: f32) -> Self {
        self.set_truncation(t);
        self
    }

    /// Cut every vertex off, `t` ([`TRUNCATION_RANGE`]) of the way down to
    /// its edges' midpoints: 0 = the solid, 1 = rectified (a cube's
    /// cuboctahedron). The result is scaled back to circumradius 1, so a
    /// cube at 2 / (2 + √2) is exactly the truncated cube.
    pub fn set_truncation(&mut self, t: f32) {
        let t = if t.is_finite() { t.clamp(TRUNCATION_RANGE.0, TRUNCATION_RANGE.1) } else { 0.0 };
        let t = if t < TRUNCATION_NONE { 0.0 } else { t };
        if t == self.trunc {
            return;
        }
        self.trunc = t;
        let c = cuts(self.kind);
        let d = |k: usize| {
            let (r, m) = c.reach[k];
            r - t * (r - m)
        };
        // the new circumradius: the farthest end of any edge's surviving middle
        let mut circum = if t == 0.0 { 1.0 } else { 0.0f32 };
        if t > 0.0 {
            for &(a, b, ka, kb) in &c.edges {
                for (v, w, k) in [(a, b, ka), (b, a, kb)] {
                    let r = v.length();
                    let s = ((r - d(k)) / (r - w.dot(v) / r).max(1e-6)).clamp(0.0, 0.5);
                    circum = circum.max((v + (w - v) * s).length());
                }
            }
        }
        let circum = circum.max(1e-3);
        for k in 0..self.n {
            self.offs[k] = self.base_offs[k] / circum;
            self.rho[k] = self.base_rho[k] / circum;
        }
        self.n_cut = if t > 0.0 { c.axes.len() } else { 0 };
        for k in 0..self.n_cut {
            self.cut_axes[k] = c.axes[k];
            self.cut_offs[k] = d(k) / circum;
        }
        self.inradius = self.offs[..self.n].iter().chain(&self.cut_offs[..self.n_cut]).copied().fold(f32::INFINITY, f32::min);
        self.refresh_dishes();
        self.refresh_pieces();
    }

    /// Truncation factor, [`TRUNCATION_RANGE`].
    pub fn truncation(&self) -> f32 {
        self.trunc
    }

    /// The vertex cuts (normals, offsets; symmetric like the faces), for the
    /// GPU: none untruncated.
    pub fn cut_planes(&self) -> (&[Vec3A], &[f32]) {
        (&self.cut_axes[..self.n_cut], &self.cut_offs[..self.n_cut])
    }

    /// Curvature / 10 and each axis's dish (centre distance, radius), for the GPU.
    pub fn curve_params(&self) -> (f32, &[(f32, f32)]) {
        (self.curve, &self.dish[..self.n])
    }

    pub fn kind(&self) -> SolidKind {
        self.kind
    }

    /// The face planes as [`Polyhedron::eval`] tests them (circumradius 1):
    /// normals, offsets, and whether each also stands for its negated twin.
    pub fn planes(&self) -> (&[Vec3A], &[f32], bool) {
        (&self.axes[..self.n], &self.offs[..self.n], self.symmetric)
    }

    /// Distance from the centre to the nearest face.
    pub fn inradius(&self) -> f32 {
        self.inradius
    }

    /// All face planes (normal, offset), both members of symmetric pairs,
    /// the vertex cuts' too when truncated.
    pub fn face_planes(&self) -> Vec<(Vec3A, f32)> {
        let mut out = full_planes(&self.axes[..self.n], &self.offs[..self.n], self.symmetric);
        out.extend(full_planes(&self.cut_axes[..self.n_cut], &self.cut_offs[..self.n_cut], self.symmetric));
        out
    }

    /// Vertices at circumradius 1.
    pub fn vertices(&self) -> Vec<Vec3A> {
        enumerate_vertices(&self.face_planes())
    }

    /// Edges as `(vertex a, vertex b, face 1, face 2)`, indexing
    /// [`vertices`](Self::vertices) and [`face_planes`](Self::face_planes):
    /// two vertices form an edge exactly when they share two faces.
    pub fn edges(&self) -> Vec<(usize, usize, usize, usize)> {
        let planes = self.face_planes();
        let verts = self.vertices();
        let on: Vec<Vec<usize>> = verts
            .iter()
            .map(|v| (0..planes.len()).filter(|&f| (v.dot(planes[f].0) - planes[f].1).abs() < 1e-3).collect())
            .collect();
        let mut out = Vec::new();
        for a in 0..verts.len() {
            for b in a + 1..verts.len() {
                let shared: Vec<usize> = on[a].iter().copied().filter(|f| on[b].contains(f)).collect();
                if shared.len() >= 2 {
                    out.push((a, b, shared[0], shared[1]));
                }
            }
        }
        out
    }

    /// Signed distance (a bound outside near edges/vertices) for circumradius 1.
    ///
    /// Curved solids stay valid bounds (never more than the true distance):
    /// convex ones blend the flat bound with the circumsphere's exact
    /// distance (a convex blend of 1-Lipschitz functions), concave ones
    /// intersect the flat solid with the outsides of the dish spheres, cut
    /// the vertex points off with the tip sphere and scale back up by as
    /// much ([`TIP_CUT`]). Either way the solid stays inside its circumsphere.
    ///
    /// Exploding, it is the union of the pieces, each its face's plate: the
    /// face alone (flat, bulged or dished) down to a shell [`SHELL`] under
    /// it, cut to the face's polygon by its cone (the bound of the cone's
    /// sides, each a plane through the centre, is exact) and moved out along
    /// the face's normal. Each piece sits in a ball ([`plate_ball`]): the one whose ball is nearest is measured first,
    /// then only those whose ball is nearer than the best so far (the
    /// others are sure to be further: the result stays a bound).
    #[inline(always)]
    pub fn eval(&self, p: Vec3A) -> f32 {
        if self.burst == 0.0 {
            return self.eval_whole(p);
        }
        let ball = |f: usize| {
            let (h, r) = self.piece_ball[f];
            (p - self.piece_n[f] * (h + self.burst)).length() - r
        };
        // the nearest group's nearest piece first
        let mut glb = [0.0f32; MAX_GROUPS];
        let mut near = 0;
        for (g, &(c, r)) in self.group_ball[..self.n_groups].iter().enumerate() {
            glb[g] = (p - c).length() - r;
            if glb[g] < glb[near] {
                near = g;
            }
        }
        let (s, l) = self.groups[near];
        let (mut first, mut lo) = (s as usize, f32::INFINITY);
        for f in s as usize..(s + l) as usize {
            let d = ball(f);
            if d < lo {
                (first, lo) = (f, d);
            }
        }
        // (each piece no nearer than its ball either: the larger of the two
        // bounds, which steps much further through the empty space between
        // the pieces)
        let mut best = self.piece(first, p, f32::INFINITY).max(lo);
        // then only the groups, and in them the pieces, nearer than that
        for (g, &(s, l)) in self.groups[..self.n_groups].iter().enumerate() {
            if glb[g] < best {
                for f in s as usize..(s + l) as usize {
                    let d = ball(f);
                    if f != first && d < best {
                        best = best.min(self.piece(f, p, best).max(d));
                    }
                }
            }
        }
        best
    }

    /// The pieces a ray (in the solid's frame, `rd` a unit vector) can hit
    /// between `t0` and `t1`: those whose balls, `pad` wider, it meets there
    /// (a bit per piece), and the stretch of it inside any of them (`None`:
    /// none).
    pub fn pieces_hit(&self, ro: Vec3A, rd: Vec3A, t0: f32, t1: f32, pad: f32) -> Option<(u128, f32, f32)> {
        let (mut mask, mut lo, mut hi) = (0u128, f32::INFINITY, f32::NEG_INFINITY);
        for f in 0..self.n_pieces {
            let (h, r) = self.piece_ball[f];
            let oc = ro - self.piece_n[f] * (h + self.burst);
            let b = oc.dot(rd);
            let r = r + pad;
            let disc = b * b - (oc.length_squared() - r * r);
            if disc < 0.0 {
                continue;
            }
            let q = disc.sqrt();
            let (a, z) = (-b - q, -b + q);
            if z < t0 || a > t1 {
                continue;
            }
            mask |= 1 << f;
            lo = lo.min(a);
            hi = hi.max(z);
        }
        (mask != 0).then_some((mask, lo, hi))
    }

    /// [`Self::eval`] of only the pieces in `mask` (a bit each), or anything
    /// at least `best` once they are sure to be no nearer: for a ray that
    /// can hit no others ([`Self::pieces_hit`]).
    pub fn eval_pieces(&self, p: Vec3A, mask: u128, mut best: f32) -> f32 {
        let mut m = mask;
        while m != 0 {
            let f = m.trailing_zeros() as usize;
            m &= m - 1;
            let (h, r) = self.piece_ball[f];
            let ball = (p - self.piece_n[f] * (h + self.burst)).length() - r;
            if ball < best {
                best = best.min(self.piece(f, p, best).max(ball));
            }
        }
        best
    }

    /// [`Self::eval`] measuring every piece, each cut by every other face
    /// (as it was before the balls and neighbours; for the tests).
    #[cfg(test)]
    fn eval_every_piece(&self, p: Vec3A) -> f32 {
        (0..self.n_pieces).map(|f| self.piece_sides(f, p, f32::INFINITY, true)).fold(f32::INFINITY, f32::min)
    }

    #[inline(always)]
    fn eval_whole(&self, p: Vec3A) -> f32 {
        if self.curve == 0.0 {
            self.eval_flat(p)
        } else if self.curve > 0.0 {
            let flat = self.eval_flat(p);
            flat + self.curve * (p.length() - 1.0 - flat)
        } else {
            let tip = self.tip_radius();
            let p = p * tip;
            let pp = p.length_squared();
            let mut m = self.eval_flat(p).max(pp.sqrt() - tip);
            for k in 0..self.n {
                let x = p.dot(self.axes[k]);
                let x = if self.symmetric { x.abs() } else { x };
                let (cd, r) = self.dish[k];
                let dx = x - cd;
                m = m.max(r - ((pp - x * x).max(0.0) + dx * dx).sqrt());
            }
            m / tip
        }
    }

    #[inline(always)]
    fn eval_flat(&self, p: Vec3A) -> f32 {
        let m = self.eval_faces(p);
        if self.n_cut == 0 {
            return m;
        }
        let (axes, offs) = (&self.cut_axes[..self.n_cut], &self.cut_offs[..self.n_cut]);
        if self.symmetric {
            axes.iter().zip(offs).fold(m, |m, (a, o)| m.max(p.dot(*a).abs() - o))
        } else {
            axes.iter().zip(offs).fold(m, |m, (a, o)| m.max(p.dot(*a) - o))
        }
    }

    #[inline(always)]
    fn eval_faces(&self, p: Vec3A) -> f32 {
        match self.kind {
            SolidKind::Cube => p.abs().max_element() - self.offs[0],
            SolidKind::Octahedron => p.abs().element_sum() * INV_SQRT3 - self.offs[0],
            _ => {
                let axes = &self.axes[..self.n];
                let offs = &self.offs[..self.n];
                let mut m = f32::MIN;
                if self.symmetric {
                    for (a, o) in axes.iter().zip(offs) {
                        m = m.max(p.dot(*a).abs() - o);
                    }
                } else {
                    for (a, o) in axes.iter().zip(offs) {
                        m = m.max(p.dot(*a) - o);
                    }
                }
                m
            }
        }
    }
}

/// The solids' own model frame in world axes. The polyhedra keep their
/// standard coordinates, set up with y up; the world has z up, so the model
/// is turned a quarter turn about x (model y → world z, model z → world −y).
pub const MODEL_TO_WORLD: Mat3A = Mat3A::from_cols(Vec3A::X, Vec3A::Z, Vec3A::NEG_Y);

/// The solid's rotation R = Rz(yaw) · Rx(pitch) · [`MODEL_TO_WORLD`] (yaw
/// about the vertical axis); returns R⁻¹ = Rᵀ, world to model.
pub fn inverse_rotation(pitch: f32, yaw: f32) -> Mat3A {
    (Mat3A::from_rotation_z(yaw) * Mat3A::from_rotation_x(pitch) * MODEL_TO_WORLD).transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    const EPS: f32 = 1e-4;

    #[test]
    fn ids_roundtrip() {
        for k in SolidKind::ALL {
            assert_eq!(SolidKind::from_id(k.id()), Some(k));
        }
        assert_eq!(SolidKind::from_id("Rhombic_Dodecahedron"), Some(SolidKind::RhombicDodecahedron));
        assert_eq!(SolidKind::from_id("sphere"), None);
    }

    #[test]
    fn face_and_vertex_counts() {
        for k in SolidKind::ALL {
            let p = Polyhedron::new(k);
            let (faces, verts) = k.counts();
            assert_eq!(p.face_planes().len(), faces, "{k:?} faces");
            assert_eq!(p.vertices().len(), verts, "{k:?} vertices");
        }
    }

    #[test]
    fn circumradius_is_one() {
        for k in SolidKind::ALL {
            let vs = Polyhedron::new(k).vertices();
            let max = vs.iter().map(|q| q.length()).fold(0.0, f32::max);
            assert!((max - 1.0).abs() < EPS, "{k:?} R={max}");
            if k.vertex_uniform() {
                for q in &vs {
                    assert!((q.length() - 1.0).abs() < 2e-4, "{k:?} non-uniform vertex {q:?}");
                }
            }
        }
    }

    #[test]
    fn uniform_edge_lengths_for_archimedean() {
        // Regular faces ⇒ every edge has the same length; compare each
        // vertex's nearest-neighbour distance.
        for k in SolidKind::ALL.into_iter().filter(|k| k.vertex_uniform()) {
            let vs = Polyhedron::new(k).vertices();
            let nn: Vec<f32> = vs
                .iter()
                .map(|a| vs.iter().filter(|b| *b != a).map(|b| (*a - *b).length()).fold(f32::MAX, f32::min))
                .collect();
            let (lo, hi) = nn.iter().fold((f32::MAX, 0.0f32), |(l, h), &x| (l.min(x), h.max(x)));
            assert!(hi - lo < 2e-3, "{k:?} edges {lo}..{hi}");
        }
    }

    #[test]
    fn edges_satisfy_euler() {
        for k in SolidKind::ALL {
            let p = Polyhedron::new(k);
            let (f, v) = k.counts();
            let e = p.edges();
            assert_eq!(e.len(), v + f - 2, "{k:?}: V - E + F = 2");
            let vs = p.vertices();
            let fs = p.face_planes();
            for &(a, b, f1, f2) in &e {
                assert!(a != b && f1 != f2);
                // the edge midpoint lies on the surface
                let m = (vs[a] + vs[b]) * 0.5;
                assert!(p.eval(m).abs() < EPS, "{k:?}");
                assert!((m.dot(fs[f1].0) - fs[f1].1).abs() < 1e-3);
            }
        }
    }

    #[test]
    fn zero_at_vertices() {
        for k in SolidKind::ALL {
            let p = Polyhedron::new(k);
            for vert in p.vertices() {
                let d = p.eval(vert);
                assert!(d.abs() < EPS, "{k:?} vertex {vert:?} d={d}");
            }
        }
    }

    #[test]
    fn zero_at_face_centers() {
        for k in SolidKind::ALL {
            let p = Polyhedron::new(k);
            for (n, o) in p.face_planes() {
                let d = p.eval(n * o);
                assert!(d.abs() < EPS, "{k:?} face {n:?} d={d}");
            }
        }
    }

    #[test]
    fn negative_inside_positive_outside() {
        for k in SolidKind::ALL {
            let p = Polyhedron::new(k);
            assert!((p.eval(Vec3A::ZERO) + p.inradius()).abs() < EPS, "{k:?}");
            assert!(p.eval(Vec3A::new(0.0, 2.0, 0.0)) > 0.0);
            for vert in p.vertices() {
                assert!(p.eval(vert * 0.5) < 0.0);
                assert!(p.eval(vert * 1.5) > 0.0);
            }
        }
    }

    #[test]
    fn curvature_bulges_to_the_sphere_and_dishes_the_faces() {
        let mut rng = fastrand::Rng::with_seed(9);
        let rand_p = |rng: &mut fastrand::Rng, r: f32| Vec3A::new(rng.f32() * 2.0 - 1.0, rng.f32() * 2.0 - 1.0, rng.f32() * 2.0 - 1.0) * r;
        for k in SolidKind::ALL {
            let flat = Polyhedron::new(k);
            assert_eq!(flat.with_curvature(0.02).curvature(), 0.0, "tiny curvature: flat");
            let sphere = flat.with_curvature(10.0);
            let dished = flat.with_curvature(-10.0);
            let pl = flat.face_planes();
            for _ in 0..200 {
                let p = rand_p(&mut rng, 1.6);
                assert!((sphere.eval(p) - (p.length() - 1.0)).abs() < 1e-5, "{k:?} +10 is the circumsphere");
                // (scaled up by 1 / its tip radius)
                let tip = dished.tip_radius();
                assert!(dished.eval(p) >= flat.eval(p * tip) / tip - 1e-6, "{k:?} concave stays inside the flat solid");
                for c in [-10.0, -4.0, 3.0, 10.0] {
                    let s = flat.with_curvature(c);
                    if p.length() > 1.0 + 1e-4 {
                        assert!(s.eval(p) > 0.0, "{k:?} c={c}: inside the circumsphere");
                    }
                    // a valid distance bound: 1-Lipschitz
                    let q = p + rand_p(&mut rng, 0.2);
                    assert!((s.eval(p) - s.eval(q)).abs() <= (p - q).length() + 1e-4, "{k:?} c={c}");
                }
            }
            for c in [-10.0, -5.0, 5.0] {
                let s = flat.with_curvature(c);
                assert!(s.eval(Vec3A::ZERO) < 0.0, "{k:?} c={c}: the centre is solid");
                // (the outermost corners: a rhombus's or kite's nearer ones are carved too)
                assert_eq!(s.tip_radius() < 1.0, c < 0.0, "{k:?} c={c}: only dishes cut the tips");
                for v in flat.vertices().into_iter().filter(|v| v.length() > 0.999) {
                    if c > 0.0 {
                        assert!(s.eval(v).abs() < 1e-3, "{k:?} c={c}: vertices stay on the surface ({})", s.eval(v));
                    } else {
                        // deep dishes carve the vertex's own axis away below it
                        // and would leave the vertex itself a lone point on the
                        // surface: cut off, so the tip either stops clearly
                        // short of it or has a body just behind it
                        let (d, behind) = (s.eval(v), s.eval(v * 0.97));
                        assert!(d > -1e-3, "{k:?} c={c}: past the circumsphere ({d})");
                        assert!(d > 5e-3 || behind < -3e-3, "{k:?} c={c}: a lone vertex point ({d}, behind it {behind})");
                    }
                }
            }
            // each face's centre: pushed out by a bulge, carved in by a dish
            for (n, o) in pl {
                let fc = n * o;
                let rho = (0..flat.n).find(|&a| (flat.axes[a].dot(n).abs() - 1.0).abs() < 1e-4 && (flat.offs[a] - o).abs() < 1e-4).map_or(1.0, |a| flat.rho[a]);
                assert!(flat.with_curvature(5.0).eval(fc) < -1e-3, "{k:?} bulge covers the face centre");
                let d = dished.eval(fc);
                // (at least its own dish's depth: a bigger neighbour's dish can cut
                // deeper; less the rescale, which lifts the dish's floor toward it)
                let tip = dished.tip_radius();
                let want = (dish_depth(1.0, o, rho) - o * (1.0 - tip)) / tip;
                // (a small face near the circumsphere keeps only a shallow dish)
                assert!(d >= want - 2e-3 && d > 5e-3, "{k:?} dish depth at the face centre: {d}");
            }
        }
    }

    #[test]
    fn truncation_makes_the_truncated_and_rectified_solids() {
        let mut rng = fastrand::Rng::with_seed(4);
        let same = |a: &Polyhedron, b: &Polyhedron, rng: &mut fastrand::Rng, what: &str| {
            for _ in 0..400 {
                let p = Vec3A::new(rng.f32() * 2.0 - 1.0, rng.f32() * 2.0 - 1.0, rng.f32() * 2.0 - 1.0) * 1.3;
                assert!((a.eval(p) - b.eval(p)).abs() < 2e-4, "{what}: {} vs {}", a.eval(p), b.eval(p));
            }
        };
        let hidden: Vec<SolidKind> = SolidKind::ALL.into_iter().filter(|k| !SolidKind::listed().any(|l| l == *k)).collect();
        assert_eq!(hidden.len(), 5, "the five truncated solids are left out of the drop-downs");
        for k in hidden {
            let (parent, t) = k.truncation_of().unwrap();
            same(&Polyhedron::new(parent).with_truncation(t), &Polyhedron::new(k), &mut rng, k.id());
        }
        for (parent, rectified) in [
            (SolidKind::Cube, SolidKind::Cuboctahedron),
            (SolidKind::Octahedron, SolidKind::Cuboctahedron),
            (SolidKind::Dodecahedron, SolidKind::Icosidodecahedron),
            (SolidKind::Icosahedron, SolidKind::Icosidodecahedron),
            (SolidKind::Tetrahedron, SolidKind::Octahedron),
        ] {
            same(&Polyhedron::new(parent).with_truncation(1.0), &Polyhedron::new(rectified), &mut rng, parent.id());
        }
        for k in SolidKind::ALL {
            for t in [0.0, 0.2, 0.5, 0.8, 1.0] {
                let p = Polyhedron::new(k).with_truncation(t).with_curvature(-4.0);
                let max = p.vertices().iter().map(|q| q.length()).fold(0.0, f32::max);
                assert!((max - 1.0).abs() < 2e-3, "{k:?} t={t}: circumradius {max}");
                assert!(p.eval(Vec3A::ZERO) < 0.0, "{k:?} t={t}: the centre is solid");
                assert!((p.eval(Vec3A::ZERO) + p.inradius()).abs() < 1e-4 || p.curvature() != 0.0);
                for _ in 0..50 {
                    let a = Vec3A::new(rng.f32() * 2.0 - 1.0, rng.f32() * 2.0 - 1.0, rng.f32() * 2.0 - 1.0) * 1.5;
                    let b = a + Vec3A::new(rng.f32() - 0.5, rng.f32() - 0.5, rng.f32() - 0.5) * 0.3;
                    assert!((p.eval(a) - p.eval(b)).abs() <= (a - b).length() + 1e-4, "{k:?} t={t}: 1-Lipschitz");
                }
            }
            assert_eq!(Polyhedron::new(k).with_truncation(0.002).truncation(), 0.0, "tiny truncation: none");
            assert_eq!(Polyhedron::new(k).with_truncation(0.5).with_truncation(0.0).face_planes().len(), k.counts().0);
        }
    }

    #[test]
    fn bound_never_exceeds_true_distance_for_vertices() {
        for k in SolidKind::ALL {
            let p = Polyhedron::new(k);
            for vert in p.vertices() {
                let q = vert * 1.3;
                assert!(p.eval(q) <= (q - vert).length() + EPS, "{k:?}");
            }
        }
    }

    #[test]
    fn inverse_rotation_is_inverse() {
        let inv = inverse_rotation(0.7, -1.3);
        let r = Mat3A::from_rotation_z(-1.3) * Mat3A::from_rotation_x(0.7) * MODEL_TO_WORLD;
        assert!((inv * r).abs_diff_eq(Mat3A::IDENTITY, 1e-5));
        // unturned, the model's y axis is the world's vertical
        assert!((inverse_rotation(0.0, 0.0).transpose() * Vec3A::Y).abs_diff_eq(Vec3A::Z, 1e-6));
        assert_eq!(MODEL_TO_WORLD.determinant(), 1.0, "a rotation, not a mirror");
    }

    /// `cargo test --release --lib explode_cost -- --ignored --nocapture`:
    /// nanoseconds per distance, whole and exploded, by solid.
    #[test]
    #[ignore]
    fn explode_cost() {
        let pts: Vec<Vec3A> = (0..20_000)
            .map(|i| {
                let f = i as f32;
                Vec3A::new((f * 0.37).sin(), (f * 0.71).cos(), (f * 0.13).sin()) * (0.2 + 3.0 * (f * 0.017).sin().abs())
            })
            .collect();
        let time = |p: &Polyhedron| {
            let t = std::time::Instant::now();
            let mut acc = 0.0f32;
            for _ in 0..5 {
                for &q in &pts {
                    acc += p.eval(std::hint::black_box(q));
                }
            }
            std::hint::black_box(acc);
            t.elapsed().as_nanos() as f64 / (5 * pts.len()) as f64
        };
        let (mut sum_whole, mut sum_burst) = (0.0, 0.0);
        for k in SolidKind::ALL {
            let whole = Polyhedron::new(k).with_curvature(3.0);
            let burst = whole.with_burst(BURST_DEFAULT * 0.7);
            let (a, b) = (time(&whole), time(&burst));
            sum_whole += a;
            sum_burst += b;
            println!("{k:?}: {} pieces, whole {a:.0} ns, exploded {b:.0} ns ({:.1}x)", burst.pieces().len(), b / a);
        }
        println!("total: whole {sum_whole:.0} ns, exploded {sum_burst:.0} ns ({:.1}x)", sum_burst / sum_whole);
        // remaking the pieces as the truncation moves (every frame it changes)
        for k in [SolidKind::Cube, SolidKind::Icosidodecahedron, SolidKind::RhombicTriacontahedron] {
            let mut s = Polyhedron::new(k).with_burst(1.0);
            let t = std::time::Instant::now();
            for i in 0..200 {
                s.set_truncation(0.2 + 0.001 * i as f32);
            }
            println!("{k:?}: {} pieces, {:.0} us per truncation change", s.pieces().len(), t.elapsed().as_secs_f64() * 1e6 / 200.0);
        }
    }

    #[test]
    fn exploding_flies_the_faces_apart() {
        for k in SolidKind::ALL {
            for (curve, trunc) in [(0.0, 0.0), (5.0, 0.0), (-6.0, 0.0), (0.0, 0.5)] {
                let whole = Polyhedron::new(k).with_curvature(curve).with_truncation(trunc);
                assert_eq!(whole.reach(), 1.0);
                // barely apart: the same solid, but for slivers
                let near = whole.with_burst(1e-3);
                for i in 0..300 {
                    let p = Vec3A::new((i % 7) as f32 - 3.0, (i / 7 % 7) as f32 - 3.0, (i / 49) as f32 - 3.0) * 0.3 + Vec3A::splat(0.013);
                    // (against the hollow solid's distance)
                    let a = whole.eval(p);
                    let (a, b) = (a.max(-a - SHELL), near.eval(p));
                    // (inside: inside, or on a seam between pieces; outside:
                    // outside, the plates' bound looser near the corners)
                    assert!(if a < -0.01 { b < 0.005 && b > a - 0.01 } else { a > 0.01 && b > 0.0 || a.abs() <= 0.01 }, "{k:?} {curve} {trunc} at {p:?}: {a} vs {b}");
                }
                let b = BURST_MAX;
                let apart = whole.with_burst(b);
                assert_eq!(apart.reach(), 1.0 + b);
                // the centre is empty, each face's plate has flown out, and
                // behind it, hollow
                assert!(apart.eval(Vec3A::ZERO) > 0.5, "{k:?}: hollow");
                for (n, o) in whole.face_planes() {
                    let plate = (0..=200).map(|j| apart.eval(n * (j as f32 / 200.0 + b))).fold(f32::INFINITY, f32::min);
                    assert!(plate < 0.0, "{k:?} {curve} {trunc}: the face's plate along {n:?}");
                    if curve == 0.0 {
                        let behind = apart.eval(n * (o * 0.5 + b));
                        assert!(behind > 0.0, "{k:?} {trunc}: nothing behind the face: {behind}");
                    }
                }
                // nothing beyond its reach, and the bound holds along rays
                for i in 0..200 {
                    let dir = Vec3A::new((i as f32 * 1.7).sin(), (i as f32 * 2.3).cos(), (i as f32 * 0.7).sin() - 0.2).normalize();
                    assert!(apart.eval(dir * (apart.reach() + 0.01)) > 0.0);
                }
            }
        }
        assert_eq!(Polyhedron::new(SolidKind::Cube).with_burst(99.0).burst(), BURST_MAX);
        assert_eq!(Polyhedron::new(SolidKind::Cube).with_burst(f32::NAN).burst(), 0.0);
    }

    #[test]
    fn skipping_far_pieces_changes_nothing_near_them() {
        for k in SolidKind::ALL {
            // (the last two: the truncation moved since the cones were
            // measured, just short of measuring them again, either way)
            for (curve, trunc, drift) in [(0.0, 0.0, 0.0), (5.0, 0.0, 0.0), (-6.0, 0.0, 0.0), (0.0, 0.5, 0.0), (3.0, 0.3, 0.0199), (0.0, 0.6, -0.0199)] {
                for b in [0.01, BURST_MAX] {
                    let mut s = Polyhedron::new(k).with_curvature(curve).with_truncation(trunc).with_burst(b);
                    if drift != 0.0 {
                        let sampled = s.sampled_trunc;
                        s.set_truncation(trunc + drift);
                        assert_eq!(s.sampled_trunc, sampled, "{k:?}: not measured again");
                    }
                    let trunc = trunc + drift;
                    let mut near = 0;
                    for i in 0..300 {
                        let f = i as f32;
                        let jitter = Vec3A::new((f * 0.37).sin(), (f * 0.71).cos(), (f * 0.13).sin());
                        // (every other point near a piece)
                        let p = if i % 2 == 0 {
                            jitter.normalize() * (0.05 + (1.0 + b) * 1.2 * (f * 0.0173).sin().abs())
                        } else {
                            s.piece_n[i / 2 % s.n_pieces] * (b + 0.15 + 0.95 * (f * 0.0173).sin().abs()) + jitter * 0.25
                        };
                        let (fast, all) = (s.eval(p), s.eval_every_piece(p));
                        let what = format!("{k:?} curve {curve} trunc {trunc} burst {b} at {p:?}");
                        // inside the same pieces, so the surface is where it was
                        if all.abs() > 1e-4 {
                            assert_eq!(fast < 0.0, all < 0.0, "{what}: {fast} vs {all}");
                        }
                        // and no further than the pieces are (nothing inside
                        // them within that distance)
                        if all > 0.0 && all < 0.1 {
                            near += 1;
                            for j in 0..64 {
                                let z = 1.0 - (2.0 * j as f32 + 1.0) / 64.0;
                                let r = (1.0 - z * z).max(0.0).sqrt();
                                let a = j as f32 * 2.399_963;
                                let dir = Vec3A::new(r * a.cos(), r * a.sin(), z);
                                for k in [0.5, 0.9, 0.99] {
                                    let q = p + dir * fast * k;
                                    assert!(s.eval_every_piece(q) > -1e-4, "{what}: inside a piece {} away, under {fast}", fast * k);
                                }
                            }
                        }
                    }
                    assert!(near >= 2, "{k:?} {curve} {trunc} {b}: sampled near the pieces ({near})");
                    // every piece's points inside its ball
                    for f in 0..s.n_pieces {
                        let (h, r) = s.piece_ball[f];
                        let c = s.piece_n[f] * (h + b);
                        for i in 0..60 {
                            let g = i as f32;
                            let q = c + Vec3A::new((g * 0.61).sin(), (g * 0.29).cos(), (g * 0.83).sin()) * (r + 0.3) * ((g * 0.11).sin().abs());
                            if s.piece(f, q, f32::INFINITY) < 0.0 {
                                assert!((q - c).length() <= r, "{k:?}: piece {f} outside its ball");
                            }
                        }
                    }
                }
            }
        }
        // a disc's ball is about as wide as the disc
        let (h, r) = plate_ball(&[(0.5, 0.0), (0.5, 0.3), (0.42, 0.0), (0.42, 0.25)]);
        assert!(r < 0.31 && (0.42..=0.5).contains(&h), "{h} {r}");
    }

    #[test]
    fn plates_stay_in_their_balls_as_the_truncation_drifts() {
        for k in [SolidKind::Tetrahedron, SolidKind::Cube, SolidKind::Dodecahedron, SolidKind::RhombicTriacontahedron] {
            for curve in [0.0, 4.0, -6.0] {
                let mut s = Polyhedron::new(k).with_curvature(curve).with_burst(1.0);
                for step in 0..=60 {
                    s.set_truncation(step as f32 / 60.0);
                    let inside = |f: usize, q: Vec3A| {
                        let (h, r) = s.piece_ball[f];
                        (q - s.piece_n[f] * (h + s.burst)).length() <= r + 1e-4
                    };
                    let what = format!("{k:?} curve {curve} trunc {}", s.trunc);
                    // the flat plates' corners: the polygon's, and a shell under them
                    if curve == 0.0 {
                        let faces = s.face_planes();
                        for v in s.vertices() {
                            for f in 0..s.n_pieces {
                                let (n, o) = &faces[s.piece_face[f] as usize];
                                if (v.dot(*n) - o).abs() < 1e-3 {
                                    let out = n.normalize() * s.burst;
                                    assert!(inside(f, v + out), "{what}: piece {f}'s corner {v:?}");
                                    assert!(inside(f, v * ((o - SHELL) / o) + out), "{what}: piece {f}'s inner corner");
                                }
                            }
                        }
                    }
                    // any piece's points
                    for f in 0..s.n_pieces {
                        let (h, r) = s.piece_ball[f];
                        let c = s.piece_n[f] * (h + s.burst);
                        for i in 0..80 {
                            let g = i as f32 + step as f32 * 0.37;
                            let q = c + Vec3A::new((g * 0.61).sin(), (g * 0.29).cos(), (g * 0.83).sin()) * (r + 0.3) * ((g * 0.11).sin().abs());
                            if s.piece(f, q, f32::INFINITY) < 0.0 {
                                assert!(inside(f, q), "{what}: piece {f}'s point {q:?}");
                            }
                        }
                    }
                }
            }
        }
    }
}