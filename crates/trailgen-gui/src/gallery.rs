use crate::chrome;
use crate::{
    cadence,
    configuration::BasePace,
    lexicon::Glosses,
    library::SavedTrail,
    map::{
        self, candidate_color, frailest_standing, paint_trail_tube_at, trail_mark,
        trail_standing_badge, trail_standing_color,
    },
    readout,
};
use egui::{Color32, Pos2, Rect, Response, Sense, Stroke, Ui, pos2, vec2};
use serde::{Deserialize, Serialize};
use trailgen_core::{LineString, Route, TrailStanding, WalkGraph, WayKind};

pub const TILE_SIZE: egui::Vec2 = egui::Vec2::new(224.0, 146.0);
const PLATE_PAD: f32 = 4.0;
const TILE_RADIUS: u8 = 2;
const MINIATURE_SIZE: egui::Vec2 = egui::Vec2::new(192.0, 72.0);
const MINIATURE_ERROR_POINTS: f32 = 0.24;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum TrailSort {
    #[default]
    Best,
    Distance,
    Climb,
}

impl TrailSort {
    pub const ALL: [Self; 3] = [Self::Best, Self::Distance, Self::Climb];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Best => "BEST",
            Self::Distance => "DISTANCE ↓",
            Self::Climb => "CLIMB ↓",
        }
    }
}

pub fn order_candidates(routes: &[Route], sort: TrailSort) -> Vec<usize> {
    let mut slots = (0..routes.len()).collect::<Vec<_>>();
    slots.sort_by(|&left, &right| {
        let (left, right) = (&routes[left], &routes[right]);
        match sort {
            TrailSort::Best => left
                .pareto_rank
                .cmp(&right.pareto_rank)
                .then_with(|| left.score.total_cmp(&right.score)),
            TrailSort::Distance => right.metrics.distance_m.total_cmp(&left.metrics.distance_m),
            TrailSort::Climb => right.metrics.ascent_m.total_cmp(&left.metrics.ascent_m),
        }
        .then_with(|| left.name.cmp(&right.name))
    });
    slots
}

pub fn candidate_tile(
    ui: &mut Ui,
    route: &Route,
    preview: &TrailPreview,
    pace: BasePace,
    identity: usize,
    active: bool,
) -> Response {
    tile_shell(
        ui,
        route.name.as_str(),
        &route.metrics,
        pace,
        preview.standing,
        active,
        |ui, rect| {
            let color = candidate_color(identity, active);
            preview.paint(ui, rect, color);
        },
    )
}

pub struct TrailPreview {
    pub bounds: map::Footprint,
    runs: Vec<PreviewRun>,
    standing: Option<TrailStanding>,
}

struct PreviewRun {
    points: Vec<Pos2>,
    mark: map::TrailMark,
    stepped: bool,
    datum: f32,
}

impl TrailPreview {
    pub fn candidate(graph: &WalkGraph, route: &Route) -> Self {
        let mut at = route.start;
        let legs = route.edges.iter().map(|id| {
            let edge = &graph.edges[id.0];
            let reversed = at != edge.a;
            at = if reversed { edge.a } else { edge.b };
            let attr = &edge.attr;
            let mark = trail_mark(
                attr.way_kind,
                attr.standing,
                attr.marking,
                attr.terrain,
                attr.surface.as_deref(),
            );
            (
                &edge.geometry,
                reversed,
                mark,
                attr.way_kind == WayKind::Steps,
            )
        });
        Self::forge(
            &route.geometry(graph),
            legs,
            frailest_standing(route.edges.iter().map(|id| graph.edges[id.0].attr.standing)),
        )
    }

    pub fn saved(trail: &SavedTrail) -> Self {
        let legs = trail.legs.iter().map(|leg| {
            let mark = trail_mark(
                leg.way_kind,
                leg.standing,
                leg.marking,
                leg.terrain,
                leg.surface.as_deref(),
            );
            (&leg.geometry, false, mark, leg.way_kind == WayKind::Steps)
        });
        Self::forge(
            &trail.geometry(),
            legs,
            frailest_standing(trail.legs.iter().map(|leg| leg.standing)),
        )
    }

    fn forge<'a>(
        geometry: &LineString,
        legs: impl Iterator<Item = (&'a LineString, bool, map::TrailMark, bool)>,
        standing: Option<TrailStanding>,
    ) -> Self {
        let bounds = map::Footprint::cover(geometry.points.iter().copied());
        let projection = MiniatureProjection::fit(geometry, bounds);
        let mut runs = Vec::<PreviewRun>::new();
        let mut datum = 0.0;
        for (line, reversed, mark, stepped) in legs {
            let mut points = projection.project(line);
            if reversed {
                points.reverse();
            }
            let advance = cadence::polyline_length(&points);
            if let Some(run) = runs.last_mut()
                && run.mark == mark
                && run.stepped == stepped
                && run
                    .points
                    .last()
                    .zip(points.first())
                    .is_some_and(|(left, right)| left.distance(*right) <= f32::EPSILON)
            {
                run.points.extend(points.into_iter().skip(1));
            } else {
                runs.push(PreviewRun {
                    points,
                    mark,
                    stepped,
                    datum,
                });
            }
            datum += advance;
        }
        for run in &mut runs {
            run.points = simplify_miniature(&run.points);
        }
        Self {
            bounds,
            runs,
            standing,
        }
    }

    fn paint(&self, ui: &Ui, rect: Rect, color: Color32) {
        for run in &self.runs {
            let points = run
                .points
                .iter()
                .map(|point| rect.min + point.to_vec2())
                .collect::<Vec<_>>();
            let _advance = paint_trail_tube_at(
                ui.painter(),
                &points,
                5.4,
                color,
                run.mark,
                run.datum,
                run.stepped,
            );
        }
    }
}

struct MiniatureProjection {
    cos_lat: f64,
    reference: f64,
    center: [f64; 2],
    scale: f64,
}

impl MiniatureProjection {
    fn fit(route: &LineString, footprint: map::Footprint) -> Self {
        let mean_lat = route.points.iter().map(|point| point.lat).sum::<f64>()
            / route.points.len().max(1) as f64;
        let cos_lat = mean_lat.to_radians().cos();
        let [low, high] = footprint.corners;
        let bounds = [low.lon * cos_lat, low.lat, high.lon * cos_lat, high.lat];
        let width = (bounds[2] - bounds[0]).max(1.0e-12);
        let height = (bounds[3] - bounds[1]).max(1.0e-12);
        Self {
            cos_lat,
            reference: low.lon,
            center: [
                f64::midpoint(bounds[0], bounds[2]),
                f64::midpoint(bounds[1], bounds[3]),
            ],
            scale: (f64::from(MINIATURE_SIZE.x) / width).min(f64::from(MINIATURE_SIZE.y) / height),
        }
    }

    fn project(&self, line: &LineString) -> Vec<Pos2> {
        line.points
            .iter()
            .map(|point| {
                MINIATURE_SIZE.to_pos2() * 0.5
                    + vec2(
                        (map::longitude_near(point.lon, self.reference)
                            .mul_add(self.cos_lat, -self.center[0])
                            * self.scale) as f32,
                        (-(point.lat - self.center[1]) * self.scale) as f32,
                    )
            })
            .collect()
    }
}

fn simplify_miniature(points: &[Pos2]) -> Vec<Pos2> {
    if points.len() <= 2 {
        return points.to_vec();
    }
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;
    let mut frontier = vec![(0, points.len() - 1)];
    while let Some((start, end)) = frontier.pop() {
        if end <= start + 1 {
            continue;
        }
        let (slot, error) = (start + 1..end)
            .map(|slot| {
                (
                    slot,
                    point_segment_distance(points[slot], points[start], points[end]),
                )
            })
            .max_by(|left, right| left.1.total_cmp(&right.1))
            .expect("a nontrivial interval has an interior point");
        if error > MINIATURE_ERROR_POINTS {
            keep[slot] = true;
            frontier.extend([(start, slot), (slot, end)]);
        }
    }
    points
        .iter()
        .copied()
        .zip(keep)
        .filter_map(|(point, keep)| keep.then_some(point))
        .collect()
}

fn point_segment_distance(point: Pos2, start: Pos2, end: Pos2) -> f32 {
    let edge = end - start;
    let length_squared = edge.length_sq();
    if length_squared <= f32::EPSILON {
        return point.distance(start);
    }
    let progress = ((point - start).dot(edge) / length_squared).clamp(0.0, 1.0);
    point.distance(start + edge * progress)
}

pub fn saved_preview(ui: &mut Ui, trail: &SavedTrail, preview: &TrailPreview, pace: BasePace) {
    let _tile = tile_shell(
        ui,
        trail.name.as_str(),
        &trail.metrics,
        pace,
        preview.standing,
        false,
        |ui, rect| preview.paint(ui, rect, map::SELECTED_TRAIL_COLOR),
    );
    Glosses::ROUTE_METRICS.card(ui);
}

fn tile_shell(
    ui: &mut Ui,
    name: &str,
    metrics: &trailgen_core::RouteMetrics,
    pace: BasePace,
    standing: Option<TrailStanding>,
    active: bool,
    paint: impl FnOnce(&Ui, Rect),
) -> Response {
    let (rect, response) = ui.allocate_exact_size(TILE_SIZE, Sense::click());
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let plate = Plate::flat(rect);
    plate.paint(ui, response.hovered(), active);
    let well = plate.well;
    let preview = Rect::from_min_max(well.min, pos2(well.right(), well.top() + 90.0));
    let _preview = ui
        .painter()
        .rect_filled(preview, 0.0, Color32::from_rgb(8, 9, 8));
    paint_grid(ui, preview);
    paint(ui, preview.shrink2(vec2(12.0, 9.0)));
    if let Some(standing) = standing.filter(|standing| *standing != TrailStanding::Established) {
        let label = trail_standing_badge(standing);
        let galley = ui.painter().layout_no_wrap(
            label.to_owned(),
            chrome::spatial_font(ui.ctx(), 9.0, egui::FontFamily::Monospace),
            chrome::TEXT,
        );
        let badge = Rect::from_min_size(
            preview.right_top() - vec2(galley.size().x + 11.0, -5.0),
            galley.size() + vec2(7.0, 4.0),
        );
        let _fill = ui
            .painter()
            .rect_filled(badge, 1.0, trail_standing_color(standing));
        ui.painter()
            .galley(badge.min + vec2(3.5, 2.0), galley, chrome::TEXT);
    }
    let load_text = readout::load_badge(metrics);
    let load = ui.painter().layout_no_wrap(
        load_text.text().to_owned(),
        chrome::spatial_font(ui.ctx(), 9.0, egui::FontFamily::Monospace),
        chrome::TEXT,
    );
    let badge = Rect::from_min_size(
        preview.left_bottom() + vec2(5.0, -load.size().y - 9.0),
        load.size() + vec2(7.0, 4.0),
    );
    let _fill = ui
        .painter()
        .rect_filled(badge, 1.0, chrome::SURFACE.gamma_multiply(0.94));
    let _rim = ui.painter().rect_stroke(
        badge,
        1.0,
        Stroke::new(0.8_f32, chrome::EDGE_STRONG),
        egui::StrokeKind::Inside,
    );
    ui.painter()
        .galley(badge.min + vec2(3.5, 2.0), load, chrome::TEXT);

    let title = Rect::from_min_max(
        pos2(well.left() + 7.0, preview.bottom() + 6.0),
        pos2(well.right() - 7.0, well.bottom() - 5.0),
    );
    ui.painter().text(
        title.left_top(),
        egui::Align2::LEFT_TOP,
        name.to_ascii_uppercase(),
        chrome::spatial_font(ui.ctx(), 12.0, egui::FontFamily::Monospace),
        if active { chrome::HOT } else { chrome::TEXT },
    );
    let measurements = readout::tile_measurements(metrics, pace);
    ui.painter().text(
        pos2(title.left(), title.bottom()),
        egui::Align2::LEFT_BOTTOM,
        measurements.text(),
        chrome::spatial_font(ui.ctx(), 10.5, egui::FontFamily::Monospace),
        chrome::MUTED,
    );
    Glosses::ROUTE_METRICS.explain(response)
}

#[derive(Clone, Copy)]
struct Plate {
    rect: Rect,
    well: Rect,
}

impl Plate {
    fn flat(rect: Rect) -> Self {
        Self {
            rect,
            well: rect.shrink(PLATE_PAD),
        }
    }

    fn paint(self, ui: &Ui, hovered: bool, active: bool) {
        let radius = egui::CornerRadius::same(TILE_RADIUS);
        let _fill = ui.painter().rect_filled(self.rect, radius, chrome::SURFACE);
        let edge = if active {
            chrome::HOT
        } else if hovered {
            chrome::EDGE_STRONG
        } else {
            chrome::EDGE.gamma_multiply(0.55)
        };
        let _stroke = ui.painter().rect_stroke(
            self.rect,
            radius,
            Stroke::new(if active { 1.4_f32 } else { 1.0_f32 }, edge),
            egui::StrokeKind::Inside,
        );
    }
}

fn paint_grid(ui: &Ui, rect: Rect) {
    for i in 1..4 {
        let t = i as f32 / 4.0;
        let x = egui::lerp(rect.left()..=rect.right(), t);
        let y = egui::lerp(rect.top()..=rect.bottom(), t);
        ui.painter().line_segment(
            [pos2(x, rect.top()), pos2(x, rect.bottom())],
            Stroke::new(0.5_f32, chrome::EDGE.gamma_multiply(0.24)),
        );
        ui.painter().line_segment(
            [pos2(rect.left(), y), pos2(rect.right(), y)],
            Stroke::new(0.5_f32, chrome::EDGE.gamma_multiply(0.24)),
        );
    }
}
