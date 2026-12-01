use crate::{application_paths::cache_root, map::project_world};
use anyhow::Result;
use eternalist_cartography::{Archive, Cut, MAX_SOURCE_ZOOM, Origin, Region, Supply};
use sha2::{Digest as _, Sha256};
use std::{
    fmt::Write as _,
    path::{Path, PathBuf},
};
use trailgen_core::{WalkGraph, source::GeoBounds};

const CACHE_CEILING: u64 = 512 * 1_048_576;

pub fn project(
    root: &Path,
    graph: &WalkGraph,
    regions: &[GeoBounds],
    offline: bool,
) -> Result<Supply> {
    if !regions.is_empty() {
        return for_regions(root, regions, offline);
    }
    if let Some(supply) = archive_override() {
        return Ok(supply);
    }
    let path = root.join("cache/basemap.pmtiles");
    if offline {
        return Ok(Supply::archive(Archive::open(path)));
    }
    let region = Region::around(
        graph
            .vertices
            .iter()
            .map(|vertex| project_world(vertex.coord)),
    )?;
    layered(path, vec![region], MAX_SOURCE_ZOOM)
}

pub fn for_regions(root: &Path, bounds: &[GeoBounds], offline: bool) -> Result<Supply> {
    if let Some(supply) = archive_override() {
        return Ok(supply);
    }
    let path = root
        .join("cache")
        .join(format!("basemap-{}.pmtiles", region_key(bounds)));
    if offline {
        return Ok(Supply::archive(Archive::open(path)));
    }
    let regions = bounds
        .iter()
        .map(|bounds| Region::new(bounds.west, bounds.south, bounds.east, bounds.north))
        .collect::<Result<_>>()?;
    layered(path, regions, MAX_SOURCE_ZOOM)
}

pub fn bootstrap(offline: bool) -> Result<Supply> {
    if let Some(supply) = archive_override() {
        return Ok(supply);
    }
    let path = cache_root()?.join("protomaps-v4/bootstrap-us.pmtiles");
    if offline {
        return Ok(Supply::archive(Archive::open(path)));
    }
    layered(path, vec![Region::new(-125.0, 24.0, -66.0, 50.0)?], 4)
}

fn layered(path: PathBuf, regions: Vec<Region>, zoom: u8) -> Result<Supply> {
    let archive = Archive::cut(path, Cut::regions(regions, zoom)?);
    let origin = Origin::protomaps(cache_root()?, CACHE_CEILING, MAX_SOURCE_ZOOM)?;
    Ok(Supply::layered(archive, origin))
}

fn archive_override() -> Option<Supply> {
    std::env::var_os("TRAILGEN_BASEMAP_ARCHIVE")
        .map(|path| Supply::archive(Archive::open(path.into())))
}

// Managed projects already have archives under these names, including offline.
fn region_key(regions: &[GeoBounds]) -> String {
    let mut law = String::from("protomaps-v4:");
    let mut canonical = regions.to_vec();
    canonical.sort_by(|left, right| {
        left.west
            .total_cmp(&right.west)
            .then_with(|| left.south.total_cmp(&right.south))
            .then_with(|| left.east.total_cmp(&right.east))
            .then_with(|| left.north.total_cmp(&right.north))
    });
    for region in canonical {
        write!(
            law,
            "{:.8},{:.8},{:.8},{:.8};",
            region.west, region.south, region.east, region.north
        )
        .expect("write region law");
    }
    let digest = Sha256::digest(law.as_bytes());
    digest[..8]
        .iter()
        .fold(String::with_capacity(16), |mut key, byte| {
            write!(key, "{byte:02x}").expect("write region key");
            key
        })
}
