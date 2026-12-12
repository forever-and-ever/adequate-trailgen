//! Explicit graph audit exports, independent of the managed corpus writer.

use super::{GRAPH_GEOJSON, clear_graph_auxiliaries, write_atomic};
use anyhow::Result;
use std::{fmt::Write as _, path::Path};
use trailgen_core::{
    Access, Coord, CrossingControl, CrossingKind, Edge, EdgeTravel, GRAPH_CACHE, GeometryClaim,
    LineString, Provenance, Terrain, TrailMarking, TrailStanding, WalkGraph, WayKind, WayRealm,
    encode_graph, io::geojson, model::TerrainEvidence,
};

/// Export CSV and `GeoJSON` for a standalone graph, publishing the binary cache last.
pub fn store_graph(project: &Path, graph: &WalkGraph) -> Result<()> {
    let graph_cache = encode_graph(graph)?;
    clear_graph_auxiliaries(project)?;
    write_atomic(
        &project.join(GRAPH_GEOJSON),
        &serde_json::to_vec_pretty(&geojson::graph_to_geojson(graph))?,
    )?;
    write_atomic(
        &project.join("cache/edges.csv"),
        graph_edges_csv(graph).as_bytes(),
    )?;
    write_atomic(
        &project.join("cache/vertices.csv"),
        graph_vertices_csv(graph)?.as_bytes(),
    )?;
    write_atomic(&project.join(GRAPH_CACHE), &graph_cache)
}

fn graph_vertices_csv(graph: &WalkGraph) -> Result<String> {
    let mut out = String::from("vertex_id,junction_id,lon,lat,elevation_m,wkt\n");
    for vertex in &graph.vertices {
        let Coord { lon, lat, ele } = vertex.coord;
        writeln!(
            out,
            "{},{},{lon:.7},{lat:.7},{},{}",
            vertex.id.0,
            csv_cell(vertex.junction.as_ref().map_or("", |key| key.0.as_str())),
            csv_f64(ele),
            csv_cell(&point_wkt(vertex.coord))
        )?;
    }
    Ok(out)
}

fn graph_edges_csv(graph: &WalkGraph) -> String {
    let mut out = String::from(
        "edge_id,from_vertex,to_vertex,travel,length_m,ascent_m,descent_m,grade_abs_mean,grade_abs_max,sustained_steep_m,hill_slope_deg,way_kind,realm,geometry_claim,crossing_control,trail_standing,trail_marking,terrain,surface,terrain_confidence,terrain_evidence,access,access_confidence,access_provenance,road_exposure,confidence,lower_limb_load_forward_km,moving_time_forward_s,lower_limb_load_reverse_km,moving_time_reverse_s,seed_count,seed_provenance,elevation_provenance,road_crossings,water_crossings,provenance,wkt\n",
    );
    for edge in &graph.edges {
        let (roads, water) = edge_crossing_counts(edge);
        let row = [
            edge.id.0.to_string(),
            edge.a.0.to_string(),
            edge.b.0.to_string(),
            edge_travel_tag(edge.attr.travel).to_owned(),
            format!("{:.3}", edge.attr.length_m),
            format!("{:.3}", edge.attr.ascent_m),
            format!("{:.3}", edge.attr.descent_m),
            format!("{:.6}", edge.attr.grade_abs_mean),
            format!("{:.6}", edge.attr.grade_abs_max),
            format!("{:.3}", edge.attr.sustained_steep_m),
            csv_f64(edge.attr.hill_slope_deg),
            way_kind_tag(edge.attr.way_kind).to_owned(),
            way_realm_tag(edge.attr.realm).to_owned(),
            geometry_claim_tag(edge.attr.geometry_claim).to_owned(),
            crossing_control_tag(edge.attr.crossing_control).to_owned(),
            trail_standing_tag(edge.attr.standing).to_owned(),
            trail_marking_tag(edge.attr.marking).to_owned(),
            terrain_tag(edge.attr.terrain).to_owned(),
            csv_cell(edge.attr.surface.as_deref().unwrap_or("")),
            format!("{:.6}", edge.attr.terrain_confidence),
            csv_cell(&terrain_evidence_summary(&edge.attr.terrain_evidence)),
            access_tag(edge.attr.access).to_owned(),
            format!("{:.6}", edge.attr.access_confidence),
            csv_cell(&provenance_summary(&edge.attr.access_provenance)),
            format!("{:.6}", edge.attr.road_exposure),
            format!("{:.6}", edge.attr.confidence),
            format!("{:.6}", edge.attr.traversal.forward.lower_limb_load_km),
            format!("{:.3}", edge.attr.traversal.forward.moving_time_s),
            format!("{:.6}", edge.attr.traversal.reverse.lower_limb_load_km),
            format!("{:.3}", edge.attr.traversal.reverse.moving_time_s),
            edge.attr.seed_count.to_string(),
            csv_cell(&provenance_summary(&edge.attr.seed_provenance)),
            csv_cell(&provenance_summary(&edge.attr.elevation_provenance)),
            roads.to_string(),
            water.to_string(),
            csv_cell(&provenance_summary(&edge.attr.provenance)),
            csv_cell(&line_wkt(&edge.geometry)),
        ];
        out.push_str(&row.join(","));
        out.push('\n');
    }
    out
}

fn terrain_evidence_summary(evidence: &[TerrainEvidence]) -> String {
    evidence
        .iter()
        .map(|evidence| {
            let mut summary = format!(
                "{}:{:.0}%:{}",
                terrain_tag(evidence.terrain),
                evidence.confidence * 100.0,
                evidence.rationale
            );
            if let Some(provenance) = &evidence.provenance {
                summary.push(':');
                summary.push_str(&provenance_csv_label(provenance));
            }
            summary
        })
        .collect::<Vec<_>>()
        .join("|")
}

fn edge_crossing_counts(edge: &Edge) -> (u32, u32) {
    edge.attr
        .crossings
        .iter()
        .fold((0, 0), |(roads, water), crossing| match crossing.kind {
            CrossingKind::Road => (roads + crossing.count, water),
            CrossingKind::Water => (roads, water + crossing.count),
        })
}

fn provenance_summary(provenance: &[Provenance]) -> String {
    provenance
        .iter()
        .map(provenance_csv_label)
        .collect::<Vec<_>>()
        .join("|")
}

fn provenance_csv_label(provenance: &Provenance) -> String {
    let mut label = provenance.source.clone();
    for part in provenance.layer.iter().chain(&provenance.source_id) {
        label.push(':');
        label.push_str(part);
    }
    label
}

fn line_wkt(line: &LineString) -> String {
    format!(
        "LINESTRING Z ({})",
        line.points
            .iter()
            .map(coord_wkt_tuple)
            .collect::<Vec<_>>()
            .join(", ")
    )
}

fn point_wkt(coord: Coord) -> String {
    format!("POINT Z ({})", coord_wkt_tuple(&coord))
}

fn coord_wkt_tuple(coord: &Coord) -> String {
    format!(
        "{:.7} {:.7} {:.3}",
        coord.lon,
        coord.lat,
        coord.ele.unwrap_or(0.0)
    )
}

fn csv_cell(value: &str) -> String {
    if value.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_owned()
    }
}

fn csv_f64(value: Option<f64>) -> String {
    value.map_or_else(String::new, |value| format!("{value:.3}"))
}

const fn way_kind_tag(class: WayKind) -> &'static str {
    match class {
        WayKind::Unknown => "unknown",
        WayKind::Path => "path",
        WayKind::Footway => "footway",
        WayKind::Sidewalk => "sidewalk",
        WayKind::Crossing => "crossing",
        WayKind::Track => "track",
        WayKind::ServiceRoad => "service",
        WayKind::PedestrianStreet => "pedestrian",
        WayKind::Steps => "steps",
        WayKind::Bridleway => "bridleway",
        WayKind::Bushwhack => "bushwhack",
        WayKind::Roadway => "road",
        WayKind::Cycleway => "cycleway",
    }
}

const fn trail_standing_tag(standing: TrailStanding) -> &'static str {
    match standing {
        TrailStanding::Unknown => "unknown",
        TrailStanding::Established => "established",
        TrailStanding::Unmaintained => "unmaintained",
        TrailStanding::Informal => "informal",
        TrailStanding::Historical => "historical",
    }
}

const fn way_realm_tag(realm: WayRealm) -> &'static str {
    match realm {
        WayRealm::Recreational => "recreational",
        WayRealm::Connector => "connector",
        WayRealm::Urban => "urban",
    }
}

const fn geometry_claim_tag(claim: GeometryClaim) -> &'static str {
    match claim {
        GeometryClaim::Surveyed => "surveyed",
        GeometryClaim::CenterlineProxy => "centerline-proxy",
    }
}

const fn crossing_control_tag(control: CrossingControl) -> &'static str {
    match control {
        CrossingControl::None => "none",
        CrossingControl::Uncontrolled => "uncontrolled",
        CrossingControl::Marked => "marked",
        CrossingControl::Signals => "signals",
        CrossingControl::GradeSeparated => "grade-separated",
    }
}

const fn trail_marking_tag(marking: TrailMarking) -> &'static str {
    match marking {
        TrailMarking::Unknown => "unknown",
        TrailMarking::Marked => "marked",
        TrailMarking::Unmarked => "unmarked",
    }
}

const fn terrain_tag(terrain: Terrain) -> &'static str {
    match terrain {
        Terrain::Unknown => "unknown",
        Terrain::Trail => "trail",
        Terrain::Forest => "forest",
        Terrain::Alpine => "alpine",
        Terrain::Talus => "talus",
        Terrain::Scramble => "scramble",
        Terrain::Pavement => "pavement",
        Terrain::Road => "road",
        Terrain::Water => "water",
    }
}

const fn access_tag(access: Access) -> &'static str {
    match access {
        Access::Unknown => "unknown",
        Access::Open => "open",
        Access::Restricted => "restricted",
        Access::Closed => "closed",
        Access::Private => "private",
    }
}

const fn edge_travel_tag(travel: EdgeTravel) -> &'static str {
    match travel {
        EdgeTravel::Both => "both",
        EdgeTravel::Forward => "forward",
        EdgeTravel::Backward => "backward",
    }
}
