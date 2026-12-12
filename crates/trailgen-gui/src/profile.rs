use crate::chrome;
use crate::{
    library::SavedTrail,
    map::{TrailSalience, terrain_color, terrain_label},
};
use egui::{Color32, Rect, Response, Sense, Shape, Stroke, Ui, pos2, vec2};
use trailgen_core::{Route, Terrain, WalkGraph};

const TERRAIN_RIBBON_HEIGHT: f32 = 5.0;
const TERRAIN_RIBBON_GUTTER: f32 = 4.0;

pub struct ElevationProfile {
    path: Vec<PathSample>,
    samples: Vec<Sample>,
    spans: Vec<Span>,
    distance_m: f64,
    minimum_m: f64,
    maximum_m: f64,
}

#[derive(Clone, Copy)]
struct PathSample {
    distance_m: f64,
    coord: trailgen_core::Coord,
}

#[derive(Clone, Copy)]
struct Sample {
    distance_m: f64,
    elevation_m: f64,
}

#[derive(Clone, Copy)]
struct Span {
    from_m: f64,
    to_m: f64,
    terrain: Terrain,
}

#[derive(Clone, Copy)]
struct ProfileLanes {
    elevation: Rect,
    terrain: Rect,
}

impl ProfileLanes {
    fn cleave(plot: Rect) -> Self {
        let terrain = Rect::from_min_max(
            pos2(plot.left(), plot.bottom() - TERRAIN_RIBBON_HEIGHT),
            plot.right_bottom(),
        );
        let elevation = Rect::from_min_max(
            plot.min,
            pos2(plot.right(), terrain.top() - TERRAIN_RIBBON_GUTTER),
        );
        Self { elevation, terrain }
    }
}

pub struct ProfileResponse {
    pub response: Response,
    pub hovered_m: Option<f64>,
}

impl ElevationProfile {
    pub fn forge(graph: &WalkGraph, route: &Route) -> Option<Self> {
        Self::from_legs(
            route
                .steps(graph)
                .map(|step| (step.points(), step.edge.attr.terrain)),
            route.metrics.distance_m,
        )
    }

    pub fn forge_saved(trail: &SavedTrail) -> Option<Self> {
        Self::from_legs(
            trail
                .legs
                .iter()
                .map(|leg| (leg.geometry.points.iter().copied(), leg.terrain)),
            trail.metrics.distance_m,
        )
    }

    fn from_legs<I: Iterator<Item = trailgen_core::Coord>>(
        legs: impl IntoIterator<Item = (I, Terrain)>,
        measured_distance_m: f64,
    ) -> Option<Self> {
        let mut path = Vec::new();
        let mut samples = Vec::new();
        let mut spans: Vec<Span> = Vec::new();
        let mut raw_distance_m = 0.0;
        for (line, terrain) in legs {
            let from_m = raw_distance_m;
            let mut previous: Option<trailgen_core::Coord> = None;
            for coord in line {
                if let Some(prior) = previous.replace(coord) {
                    raw_distance_m += prior.haversine_m(coord);
                }
                path.push(PathSample {
                    distance_m: raw_distance_m,
                    coord,
                });
                if let Some(elevation_m) = coord.ele.filter(|value| value.is_finite()) {
                    samples.push(Sample {
                        distance_m: raw_distance_m,
                        elevation_m,
                    });
                }
            }
            annex_span(&mut spans, from_m, raw_distance_m, terrain);
        }
        if samples.len() < 2 || raw_distance_m <= f64::EPSILON {
            return None;
        }
        let rescale = measured_distance_m / raw_distance_m;
        for sample in &mut samples {
            sample.distance_m *= rescale;
        }
        for sample in &mut path {
            sample.distance_m *= rescale;
        }
        for span in &mut spans {
            span.from_m *= rescale;
            span.to_m *= rescale;
        }
        let minimum_m = samples
            .iter()
            .map(|sample| sample.elevation_m)
            .fold(f64::INFINITY, f64::min);
        let maximum_m = samples
            .iter()
            .map(|sample| sample.elevation_m)
            .fold(f64::NEG_INFINITY, f64::max);
        Some(Self {
            path,
            samples,
            spans,
            distance_m: measured_distance_m,
            minimum_m,
            maximum_m,
        })
    }

    pub fn show(&self, ui: &mut Ui, height: f32, locked_m: Option<f64>) -> ProfileResponse {
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
        let painter = ui.painter_at(rect);
        let _ground = painter.rect_filled(rect, 1.0, chrome::CONTROL);
        let _edge = painter.rect_stroke(
            rect,
            1.0,
            Stroke::new(1.0_f32, chrome::EDGE),
            egui::StrokeKind::Inside,
        );
        let plot = Rect::from_min_max(rect.min + vec2(42.0, 18.0), rect.max - vec2(10.0, 24.0));
        let lanes = ProfileLanes::cleave(plot);
        self.paint_grid(&painter, lanes);
        self.paint_elevation(&painter, lanes.elevation);
        self.paint_terrain(&painter, lanes.terrain);
        let hovered_m = self.hovered_distance(plot, &response);
        if let Some(distance_m) = locked_m.or(hovered_m) {
            self.paint_probe(ui, &painter, lanes, distance_m);
        }
        ProfileResponse {
            response,
            hovered_m,
        }
    }

    fn paint_grid(&self, painter: &egui::Painter, lanes: ProfileLanes) {
        let plot = lanes.elevation;
        for i in 0..=4 {
            let t = i as f32 / 4.0;
            let y = egui::lerp(plot.bottom()..=plot.top(), t);
            painter.line_segment(
                [pos2(plot.left(), y), pos2(plot.right(), y)],
                Stroke::new(0.6_f32, chrome::EDGE.gamma_multiply(0.45)),
            );
        }
        for i in 0..=4 {
            let t = f64::from(i) / 4.0;
            let x = egui::lerp(plot.left()..=plot.right(), t as f32);
            painter.line_segment(
                [pos2(x, plot.top()), pos2(x, plot.bottom())],
                Stroke::new(0.6_f32, chrome::EDGE.gamma_multiply(0.35)),
            );
            if let Some(label) = distance_notch(self.distance_m, i) {
                painter.text(
                    pos2(x, lanes.terrain.bottom() + 6.0),
                    egui::Align2::CENTER_TOP,
                    label,
                    chrome::spatial_font(painter.ctx(), 10.0, egui::FontFamily::Monospace),
                    chrome::MUTED,
                );
            }
        }
        painter.text(
            pos2(plot.left() - 6.0, plot.top()),
            egui::Align2::RIGHT_TOP,
            format!("{:.0} m", self.maximum_m),
            chrome::spatial_font(painter.ctx(), 10.0, egui::FontFamily::Monospace),
            chrome::MUTED,
        );
        painter.text(
            pos2(plot.left() - 6.0, plot.bottom()),
            egui::Align2::RIGHT_BOTTOM,
            format!("{:.0} m", self.minimum_m),
            chrome::spatial_font(painter.ctx(), 10.0, egui::FontFamily::Monospace),
            chrome::MUTED,
        );
        painter.text(
            pos2(plot.left(), lanes.terrain.bottom() + 6.0),
            egui::Align2::LEFT_TOP,
            "DISTANCE · KM",
            chrome::spatial_font(painter.ctx(), 9.0, egui::FontFamily::Monospace),
            chrome::MUTED,
        );
    }

    fn paint_terrain(&self, painter: &egui::Painter, ribbon: Rect) {
        let mut mesh = egui::Mesh::default();
        mesh.reserve_vertices(self.spans.len() * 4);
        mesh.reserve_triangles(self.spans.len() * 2);
        for span in &self.spans {
            let left = self.x(ribbon, span.from_m);
            let right = self.x(ribbon, span.to_m);
            let color = terrain_color(span.terrain, TrailSalience::Context);
            let first = mesh.vertices.len() as u32;
            mesh.colored_vertex(pos2(left, ribbon.top()), color);
            mesh.colored_vertex(pos2(left, ribbon.bottom()), color);
            mesh.colored_vertex(pos2(right, ribbon.top()), color);
            mesh.colored_vertex(pos2(right, ribbon.bottom()), color);
            mesh.add_triangle(first, first + 1, first + 2);
            mesh.add_triangle(first + 2, first + 1, first + 3);
        }
        let _ribbon = painter.add(Shape::mesh(mesh));
    }

    fn paint_elevation(&self, painter: &egui::Painter, plot: Rect) {
        let points = self
            .samples
            .iter()
            .map(|sample| {
                pos2(
                    self.x(plot, sample.distance_m),
                    self.y(plot, sample.elevation_m),
                )
            })
            .collect::<Vec<_>>();
        let mut fill = egui::Mesh::default();
        fill.reserve_vertices(points.len() * 2);
        fill.reserve_triangles(points.len().saturating_sub(1) * 2);
        for point in &points {
            fill.colored_vertex(*point, Color32::from_rgb(43, 22, 18));
            fill.colored_vertex(pos2(point.x, plot.bottom()), Color32::from_rgb(43, 22, 18));
        }
        for slot in 0..points.len().saturating_sub(1) {
            let top = (slot * 2) as u32;
            fill.add_triangle(top, top + 1, top + 2);
            fill.add_triangle(top + 2, top + 1, top + 3);
        }
        let _fill = painter.add(Shape::mesh(fill));
        let _line = painter.add(Shape::line(
            points,
            Stroke::new(1.8_f32, crate::map::SELECTED_TRAIL_COLOR),
        ));
    }

    fn hovered_distance(&self, plot: Rect, response: &Response) -> Option<f64> {
        let pointer = response
            .hover_pos()
            .filter(|pointer| plot.contains(*pointer))?;
        let distance_m = f64::from((pointer.x - plot.left()) / plot.width()) * self.distance_m;
        self.samples
            .iter()
            .min_by(|a, b| {
                (a.distance_m - distance_m)
                    .abs()
                    .total_cmp(&(b.distance_m - distance_m).abs())
            })
            .map(|sample| sample.distance_m)
    }

    fn paint_probe(&self, ui: &Ui, canvas: &egui::Painter, lanes: ProfileLanes, distance_m: f64) {
        let Some(sample) = self.samples.iter().min_by(|a, b| {
            (a.distance_m - distance_m)
                .abs()
                .total_cmp(&(b.distance_m - distance_m).abs())
        }) else {
            return;
        };
        let plot = lanes.elevation;
        let x = self.x(plot, sample.distance_m);
        let y = self.y(plot, sample.elevation_m);
        canvas.line_segment(
            [pos2(x, plot.top()), pos2(x, lanes.terrain.bottom())],
            Stroke::new(1.0_f32, chrome::HOT),
        );
        let _dot = canvas.circle_filled(pos2(x, y), 3.2, chrome::HOT);
        let terrain = self
            .spans
            .iter()
            .find(|span| sample.distance_m >= span.from_m && sample.distance_m <= span.to_m)
            .map_or(Terrain::Unknown, |span| span.terrain);
        let text = format!(
            "{:.2} KM  ·  {:.0} M  ·  {}",
            sample.distance_m / 1_000.0,
            sample.elevation_m,
            terrain_label(terrain)
        );
        let galley = canvas.layout_no_wrap(
            text,
            chrome::spatial_font(canvas.ctx(), 11.0, egui::FontFamily::Monospace),
            chrome::TEXT,
        );
        let label = Rect::from_min_size(
            pos2(
                (x + 8.0).min(plot.right() - galley.size().x - 10.0),
                plot.top() + 7.0,
            ),
            galley.size() + vec2(10.0, 6.0),
        );
        let _plate = canvas.rect_filled(label, 1.0, chrome::RAISED);
        let _rim = canvas.rect_stroke(
            label,
            1.0,
            Stroke::new(1.0_f32, chrome::EDGE_STRONG),
            egui::StrokeKind::Inside,
        );
        canvas.galley(label.min + vec2(5.0, 3.0), galley, chrome::TEXT);
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(50));
    }

    pub fn coord_at(&self, distance_m: f64) -> Option<trailgen_core::Coord> {
        let distance_m = distance_m.clamp(0.0, self.distance_m);
        let east = self
            .path
            .partition_point(|sample| sample.distance_m <= distance_m);
        let Some(west) = east.checked_sub(1).and_then(|west| self.path.get(west)) else {
            return self.path.first().map(|sample| sample.coord);
        };
        let Some(east) = self.path.get(east) else {
            return Some(west.coord);
        };
        let span_m = east.distance_m - west.distance_m;
        let t = if span_m <= f64::EPSILON {
            0.0
        } else {
            (distance_m - west.distance_m) / span_m
        };
        Some(west.coord.lerp(east.coord, t.clamp(0.0, 1.0)))
    }

    fn x(&self, plot: Rect, distance_m: f64) -> f32 {
        egui::lerp(
            plot.left()..=plot.right(),
            (distance_m / self.distance_m.max(1.0)) as f32,
        )
    }

    fn y(&self, plot: Rect, elevation_m: f64) -> f32 {
        let span = (self.maximum_m - self.minimum_m).max(1.0);
        egui::lerp(
            plot.bottom()..=plot.top(),
            ((elevation_m - self.minimum_m) / span) as f32,
        )
    }
}

fn distance_notch(distance_m: f64, slot: u8) -> Option<String> {
    (slot != 0).then(|| format!("{:.1}", distance_m * f64::from(slot) / 4_000.0))
}

fn annex_span(spans: &mut Vec<Span>, from_m: f64, to_m: f64, terrain: Terrain) {
    if to_m <= from_m {
        return;
    }
    if let Some(tail) = spans.last_mut().filter(|tail| tail.terrain == terrain) {
        tail.to_m = to_m;
    } else {
        spans.push(Span {
            from_m,
            to_m,
            terrain,
        });
    }
}
