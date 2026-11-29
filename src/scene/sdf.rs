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
        }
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
    #[inline(always)]
    pub fn eval(&self, p: Vec3A) -> f32 {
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
}
