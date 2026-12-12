use crate::constraints::{ConstraintVerdict, LoopConstraints};
use crate::geo::{Coord, LineString};
use crate::model::{
    Access, CrossingKind, Edge, EdgeAttr, EdgeId, GradeDistribution, Terrain, VertexId, WalkGraph,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const LOW_CONFIDENCE_THRESHOLD: f64 = 0.6;

#[derive(
    Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum RouteShape {
    #[default]
    Loop,
    FigureEight,
    OutAndBack,
    Open,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Route {
    pub name: String,
    pub start: VertexId,
    pub edges: Vec<EdgeId>,
    #[serde(default)]
    pub pareto_rank: u32,
    pub metrics: RouteMetrics,
    pub verdict: ConstraintVerdict,
    #[serde(default)]
    pub score: f64,
}

impl Route {
    #[must_use]
    pub fn from_edges(
        name: impl Into<String>,
        graph: &WalkGraph,
        start: VertexId,
        edges: Vec<EdgeId>,
        constraints: &LoopConstraints,
    ) -> Self {
        let metrics = RouteMetrics::measure(graph, start, &edges);
        let verdict = constraints.judge(&metrics);
        let score = route_score(&metrics, &verdict);
        Self {
            name: name.into(),
            start,
            edges,
            pareto_rank: 0,
            metrics,
            verdict,
            score,
        }
    }

    #[must_use]
    pub fn computed_score(&self) -> f64 {
        route_score(&self.metrics, &self.verdict)
    }

    /// Traverse the already-bound route without copying its edge geometries.
    /// The graph must be the one on which the route was realized.
    pub fn steps<'a>(&'a self, graph: &'a WalkGraph) -> impl Iterator<Item = RouteStep<'a>> {
        directed_steps(graph, self.start, &self.edges)
    }

    #[must_use]
    pub fn geometry(&self, graph: &WalkGraph) -> LineString {
        let mut points = Vec::new();
        for step in legal_steps(graph, self.start, &self.edges) {
            points.extend(step.points().skip(usize::from(!points.is_empty())));
        }
        LineString::unchecked(points)
    }
}

/// An edge in the direction a route uses it.
#[derive(Clone, Copy)]
pub struct RouteStep<'a> {
    pub edge: &'a Edge,
    pub from: VertexId,
    pub to: VertexId,
}

impl<'a> RouteStep<'a> {
    pub fn points(self) -> impl Iterator<Item = Coord> + 'a {
        let mut points = self.edge.geometry.points.iter().copied();
        let forward = self.from == self.edge.a;
        std::iter::from_fn(move || {
            if forward {
                points.next()
            } else {
                points.next_back()
            }
        })
    }
}

#[expect(
    clippy::expect_used,
    reason = "a bound route is a directed walk on its own graph"
)]
fn directed_steps<'a>(
    graph: &'a WalkGraph,
    start: VertexId,
    edges: &'a [EdgeId],
) -> impl Iterator<Item = RouteStep<'a>> {
    let mut at = start;
    edges.iter().map(move |id| {
        let edge = &graph.edges[id.0];
        let from = at;
        at = edge.traverse(from).expect("route edge must be traversable");
        RouteStep { edge, from, to: at }
    })
}

fn legal_steps<'a>(
    graph: &'a WalkGraph,
    start: VertexId,
    edges: &'a [EdgeId],
) -> impl Iterator<Item = RouteStep<'a>> {
    let mut previous = None;
    directed_steps(graph, start, edges).inspect(move |step| {
        assert!(
            graph.turn_allowed(previous, step.from, step.edge.id),
            "route turn must be legal"
        );
        previous = Some(step.edge.id);
    })
}

#[must_use]
pub fn route_score(metrics: &RouteMetrics, verdict: &ConstraintVerdict) -> f64 {
    (100.0 - metrics.quality).mul_add(0.1, verdict.penalty)
}

pub fn rank_routes(routes: &mut [Route], constraints: &LoopConstraints) {
    for route in routes.iter_mut() {
        route.score = route.computed_score();
        route.pareto_rank = 0;
    }
    let points = routes
        .iter()
        .map(|route| ParetoPoint::from_route(route, constraints))
        .collect::<Vec<_>>();
    let mut rank = 1u32;
    for satisfied in [true, false] {
        let mut unranked = routes
            .iter()
            .enumerate()
            .filter_map(|(i, route)| (route.verdict.satisfied == satisfied).then_some(i))
            .collect::<Vec<_>>();
        while !unranked.is_empty() {
            let front = unranked
                .iter()
                .copied()
                .filter(|&i| {
                    !unranked
                        .iter()
                        .any(|&j| i != j && points[j].dominates(points[i]))
                })
                .collect::<Vec<_>>();
            for i in &front {
                routes[*i].pareto_rank = rank;
            }
            unranked.retain(|i| routes[*i].pareto_rank == 0);
            rank += 1;
        }
    }
    routes.sort_by(|a, b| {
        b.verdict.satisfied.cmp(&a.verdict.satisfied).then_with(|| {
            a.pareto_rank
                .cmp(&b.pareto_rank)
                .then_with(|| a.score.total_cmp(&b.score))
        })
    });
}

#[derive(Clone, Copy, Debug)]
struct ParetoPoint {
    constraint_penalty: f64,
    distance_deviation_m: f64,
    ascent_deviation_m: f64,
    descent_deviation_m: f64,
    lower_limb_load_deviation_km: f64,
    moving_time_deviation_s: f64,
    quality_loss: f64,
    restricted_access_fraction: f64,
    repeated_edge_fraction: f64,
}

impl ParetoPoint {
    fn from_route(route: &Route, constraints: &LoopConstraints) -> Self {
        let m = &route.metrics;
        Self {
            constraint_penalty: route.verdict.penalty,
            distance_deviation_m: range_deviation(
                m.distance_m,
                constraints.min_distance_m,
                constraints.max_distance_m,
            ),
            ascent_deviation_m: range_deviation(
                m.ascent_m,
                constraints.min_ascent_m,
                constraints.max_ascent_m,
            ),
            descent_deviation_m: range_deviation(
                m.descent_m,
                constraints.min_descent_m,
                constraints.max_descent_m,
            ),
            lower_limb_load_deviation_km: constraints.target_lower_limb_load_km.map_or_else(
                || {
                    range_deviation(
                        m.lower_limb_load_km,
                        constraints.min_lower_limb_load_km,
                        constraints.max_lower_limb_load_km,
                    )
                },
                |target| (m.lower_limb_load_km - target).abs(),
            ),
            moving_time_deviation_s: range_deviation(
                m.moving_time_s,
                constraints.min_moving_time_s,
                constraints.max_moving_time_s,
            ),
            quality_loss: 100.0 - m.quality,
            restricted_access_fraction: m.restricted_access_fraction,
            repeated_edge_fraction: m.repeated_edge_fraction,
        }
    }

    fn dominates(self, rhs: Self) -> bool {
        self.objectives()
            .into_iter()
            .zip(rhs.objectives())
            .all(|(a, b)| a <= b)
            && self
                .objectives()
                .into_iter()
                .zip(rhs.objectives())
                .any(|(a, b)| a < b)
    }

    const fn objectives(self) -> [f64; 9] {
        [
            self.constraint_penalty,
            self.distance_deviation_m,
            self.ascent_deviation_m,
            self.descent_deviation_m,
            self.lower_limb_load_deviation_km,
            self.moving_time_deviation_s,
            self.quality_loss,
            self.restricted_access_fraction,
            self.repeated_edge_fraction,
        ]
    }
}

fn range_deviation(value: f64, min: f64, max: f64) -> f64 {
    if value < min {
        min - value
    } else if value > max {
        value - max
    } else {
        0.0
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RouteMetrics {
    #[serde(default)]
    pub shape: RouteShape,
    pub distance_m: f64,
    pub ascent_m: f64,
    pub descent_m: f64,
    #[serde(default)]
    pub lower_limb_load_km: f64,
    #[serde(default)]
    pub moving_time_s: f64,
    /// Length-normalized desirability in 0–100. Physical load and moving time
    /// are deliberately absent: a severe route may still be an excellent one.
    #[serde(default)]
    pub quality: f64,
    #[serde(default)]
    pub sustained_steep_m: f64,
    #[serde(default)]
    pub grade_distribution: GradeDistribution,
    pub road_fraction: f64,
    pub low_confidence_fraction: f64,
    #[serde(default)]
    pub elevation_fraction: f64,
    #[serde(default)]
    pub restricted_access_fraction: f64,
    pub repeated_edge_fraction: f64,
    #[serde(default)]
    pub crossings: BTreeMap<CrossingKind, u32>,
    #[serde(default)]
    pub access_m: BTreeMap<Access, f64>,
    pub terrain_m: BTreeMap<Terrain, f64>,
}

impl RouteMetrics {
    #[must_use]
    pub fn measure(graph: &WalkGraph, start: VertexId, edges: &[EdgeId]) -> Self {
        let mut m = Self::default();
        let mut seen = BTreeMap::<EdgeId, usize>::new();
        let mut vertex_visits = BTreeMap::<VertexId, usize>::from([(start, 1)]);
        let mut at = start;
        let mut road_m = 0.0;
        let mut low_conf_m = 0.0;
        let mut elevation_m = 0.0;
        let mut quality_m = 0.0;
        let mut restricted_access_m = 0.0;
        let mut repeated_edge_m = 0.0;
        for RouteStep { edge, from, to } in legal_steps(graph, start, edges) {
            let traversal = edge.traversal_from(from);
            at = to;
            *vertex_visits.entry(at).or_default() += 1;
            let a = &edge.attr;
            m.distance_m += a.length_m;
            let (ascent_m, descent_m) = if from == edge.a {
                (a.ascent_m, a.descent_m)
            } else {
                (a.descent_m, a.ascent_m)
            };
            m.ascent_m += ascent_m;
            m.descent_m += descent_m;
            m.lower_limb_load_km += traversal.lower_limb_load_km;
            m.moving_time_s += traversal.moving_time_s;
            m.sustained_steep_m += a.sustained_steep_m;
            m.grade_distribution += a.grade_distribution;
            quality_m = edge_quality(a).mul_add(a.length_m, quality_m);
            elevation_m += edge
                .geometry
                .points
                .windows(2)
                .filter(|segment| segment[0].ele.is_some() && segment[1].ele.is_some())
                .map(|segment| segment[0].haversine_m(segment[1]))
                .sum::<f64>();
            road_m = a
                .length_m
                .mul_add(road_exposure_fraction(a.terrain, a.road_exposure), road_m);
            if a.confidence < LOW_CONFIDENCE_THRESHOLD {
                low_conf_m += a.length_m;
            }
            if is_restricted_access(a.access) {
                restricted_access_m += a.length_m;
            }
            for crossing in &a.crossings {
                *m.crossings.entry(crossing.kind).or_default() += crossing.count;
            }
            *m.access_m.entry(a.access).or_default() += a.length_m;
            *m.terrain_m.entry(a.terrain).or_default() += a.length_m;
            let n = seen.entry(edge.id).or_default();
            if *n > 0 {
                repeated_edge_m += a.length_m;
            }
            *n += 1;
        }
        if m.distance_m > 0.0 {
            m.road_fraction = road_m / m.distance_m;
            m.low_confidence_fraction = low_conf_m / m.distance_m;
            m.elevation_fraction = (elevation_m / m.distance_m).clamp(0.0, 1.0);
            m.quality = (100.0 * quality_m / m.distance_m).clamp(0.0, 100.0);
            m.restricted_access_fraction = restricted_access_m / m.distance_m;
            m.repeated_edge_fraction = repeated_edge_m / m.distance_m;
        }
        m.shape = classify_shape(start, at, repeated_edge_m, &vertex_visits);
        m
    }

    #[must_use]
    pub fn terrain_percentages(&self) -> BTreeMap<Terrain, f64> {
        self.terrain_m
            .iter()
            .map(|(terrain, meters)| (*terrain, meters / self.distance_m.max(1.0)))
            .collect()
    }

    #[must_use]
    pub fn access_percentages(&self) -> BTreeMap<Access, f64> {
        self.access_m
            .iter()
            .map(|(access, meters)| (*access, meters / self.distance_m.max(1.0)))
            .collect()
    }
}

fn edge_quality(attr: &EdgeAttr) -> f64 {
    let road = road_exposure_fraction(attr.terrain, attr.road_exposure);
    let uncertainty = 1.0 - attr.confidence.clamp(0.0, 1.0);
    let access = match attr.access {
        Access::Closed | Access::Private => 1.0,
        Access::Restricted => 0.25,
        Access::Unknown | Access::Open => 0.0,
    };
    1.0 - 0.70_f64
        .mul_add(road, 0.25_f64.mul_add(uncertainty, 0.50 * access))
        .clamp(0.0, 1.0)
}

#[must_use]
pub const fn is_restricted_access(access: Access) -> bool {
    matches!(
        access,
        Access::Restricted | Access::Closed | Access::Private
    )
}

const fn road_exposure_fraction(terrain: Terrain, road_exposure: f64) -> f64 {
    road_exposure
        .clamp(0.0, 1.0)
        .max(if matches!(terrain, Terrain::Road) {
            1.0
        } else {
            0.0
        })
}

fn classify_shape(
    start: VertexId,
    end: VertexId,
    repeated_edge_m: f64,
    vertex_visits: &BTreeMap<VertexId, usize>,
) -> RouteShape {
    if start != end {
        return RouteShape::Open;
    }
    if repeated_edge_m > 0.0 {
        return RouteShape::OutAndBack;
    }
    if vertex_visits
        .iter()
        .any(|(vertex, visits)| *visits > usize::from(*vertex == start) + 1)
    {
        return RouteShape::FigureEight;
    }
    RouteShape::Loop
}
