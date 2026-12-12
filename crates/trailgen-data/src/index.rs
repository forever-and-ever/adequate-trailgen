//! The index is a receipt, not an assertion that the files beside it are intact.

use super::{
    CONFLATION_REPORT, CORPUS_RECIPE, Event, GRAPH_CACHE, PARKING_CACHE_SCHEMA, PARKING_INDEX,
    ParkingCache, ParkingPlace, ProviderDescriptor, SourceFingerprint, Summary, TRAIL_INDEX,
    TrailDataConfig, TrailIndex, WalkGraph, decode_graph, fingerprint, project_config,
    read_graph_law, terrain,
};
use super::{TopographicTile, hex_digest};
use anyhow::{Context as _, Result};
use serde::Deserialize;
use sha2::{Digest as _, Sha256};
use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

/// Graph and parking places proven against one receipt, or forged together.
pub struct IndexedCorpus {
    pub summary: Summary,
    pub graph: WalkGraph,
    pub parking: Vec<ParkingPlace>,
}

/// Choose a startup shell without scanning a graph, provider, or raster on the event loop.
/// Only the worker's verified corpus may be installed.
pub fn index_hint(project: &Path, config: &TrailDataConfig) -> Result<bool> {
    Ok(TrailIndex::current(project, config, &mut drop)?.is_some())
}

/// Check the derived corpus. Its raw vector inputs are needed only to rebuild it.
pub fn indexed_summary(project: &Path) -> Result<Option<Summary>> {
    let Some(index) = TrailIndex::current(project, &project_config(project)?, &mut drop)? else {
        return Ok(None);
    };
    Ok(index.load(project)?.map(|corpus| corpus.summary))
}

/// Read the public parking places covered by the area's current receipt.
pub fn indexed_parking(project: &Path) -> Result<Vec<ParkingPlace>> {
    let Some(index) = TrailIndex::current(project, &project_config(project)?, &mut drop)? else {
        return Ok(Vec::new());
    };
    Ok(index.parking(project)?.unwrap_or_default())
}

#[derive(Clone, Debug)]
pub struct Topography {
    pub identity: String,
    pub tiles: Vec<TopographicTile>,
}

/// The content address of the indexed elevation field, without decoding its rasters.
pub fn indexed_topography_identity(project: &Path) -> Result<Option<String>> {
    Ok(topographic_index(project)?.map(|index| topographic_identity(&index)))
}

/// Read the indexed elevation field used to enrich this project's trail graph.
pub fn indexed_topography(project: &Path) -> Result<Option<Topography>> {
    let Some(index) = topographic_index(project)? else {
        return Ok(None);
    };
    let identity = topographic_identity(&index);
    let tiles = index
        .elevation
        .iter()
        .map(|receipt| terrain::topographic_tile(project, receipt))
        .collect::<Result<Vec<_>>>()?;
    Ok(Some(Topography { identity, tiles }))
}

fn topographic_index(project: &Path) -> Result<Option<TrailIndex>> {
    Ok(
        TrailIndex::current(project, &project_config(project)?, &mut drop)?
            .filter(|index| !index.elevation.is_empty()),
    )
}

fn topographic_identity(index: &TrailIndex) -> String {
    let mut identity = Sha256::new();
    for receipt in &index.elevation {
        identity.update(receipt.tile.z.to_le_bytes());
        identity.update(receipt.tile.x.to_le_bytes());
        identity.update(receipt.tile.y.to_le_bytes());
        identity.update(receipt.raw.sha256.as_bytes());
    }
    hex_digest(&identity.finalize())
}

fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("read {}", path.display())),
    }
}

fn verified(path: &Path, receipt: &SourceFingerprint) -> Result<Option<Vec<u8>>> {
    Ok(read(path)?.filter(|bytes| fingerprint(bytes) == *receipt))
}

impl TrailIndex {
    pub(super) fn current(
        project: &Path,
        config: &TrailDataConfig,
        emit: &mut impl FnMut(Event),
    ) -> Result<Option<Self>> {
        // A prior recipe need not even deserialize as the current receipt.
        #[derive(Deserialize)]
        struct Revision {
            schema: u8,
        }
        let Some(raw) = read(&project.join(TRAIL_INDEX))? else {
            return Ok(None);
        };
        let Ok(revision) = serde_json::from_slice::<Revision>(&raw) else {
            return Ok(None);
        };
        if revision.schema != CORPUS_RECIPE {
            emit(Event::Upgrading);
            return Ok(None);
        }
        let Ok(index) = serde_json::from_slice::<Self>(&raw) else {
            return Ok(None);
        };
        if !index.matches(config)
            || !project.join(CONFLATION_REPORT).is_file()
            || index.law != read_graph_law(project)?
        {
            return Ok(None);
        }
        let graph = match fs::metadata(project.join(GRAPH_CACHE)) {
            Ok(graph) => graph,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => return Err(err).context("inspect cached trail graph"),
        };
        Ok((graph.is_file() && graph.len() == index.graph.bytes).then_some(index))
    }

    fn matches(&self, config: &TrailDataConfig) -> bool {
        let mut pairs = BTreeSet::new();
        let mut paths = BTreeSet::new();
        self.summary.regions == config.regions
            && self.summary.providers == config.providers
            && self.summary.elevation_tiles == self.elevation.len()
            && self
                .elevation
                .iter()
                .all(|tile| tile.raw_path == tile.tile.relative_path())
            && self.sources.len() == config.regions.len() * config.providers.len()
            && self.sources.len() == self.summary.raw_paths.len()
            && self
                .sources
                .iter()
                .zip(&self.summary.raw_paths)
                .all(|(receipt, path)| {
                    config.regions.contains(&receipt.region)
                        && config.providers.contains(&receipt.provider)
                        && receipt.adapter_revision != 0
                        && receipt.raw_path == *path
                        && paths.insert(path)
                        && pairs.insert((&receipt.provider, &receipt.region.id))
                })
    }

    pub(super) fn covers(
        &self,
        project: &Path,
        descriptors: &[ProviderDescriptor],
        terrain_expected: bool,
        verify_sources: bool,
    ) -> Result<bool> {
        if terrain_expected {
            if self
                .elevation
                .iter()
                .map(|tile| tile.tile)
                .ne(terrain::desired_tiles(&self.summary.regions))
            {
                return Ok(false);
            }
        } else if !self.elevation.is_empty() {
            return Ok(false);
        }
        for receipt in &self.sources {
            let Some(descriptor) = descriptors.iter().find(|d| d.id == receipt.provider) else {
                return Ok(false);
            };
            let path = PathBuf::from("sources")
                .join(descriptor.id.as_str())
                .join(format!("{}.{}", receipt.region.id, descriptor.extension));
            if receipt.adapter_revision != descriptor.adapter_revision
                || receipt.raw_path != path
                || (verify_sources && verified(&project.join(path), &receipt.raw)?.is_none())
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn parking(&self, project: &Path) -> Result<Option<Vec<ParkingPlace>>> {
        let Some(bytes) = verified(&project.join(PARKING_INDEX), &self.parking)? else {
            return Ok(None);
        };
        let Ok(cache) = serde_json::from_slice::<ParkingCache>(&bytes) else {
            return Ok(None);
        };
        Ok((cache.schema == PARKING_CACHE_SCHEMA
            && cache.places.len() == self.summary.inventory.parking_places)
            .then_some(cache.places))
    }

    pub(super) fn load(self, project: &Path) -> Result<Option<IndexedCorpus>> {
        let Some(parking) = self.parking(project)? else {
            return Ok(None);
        };
        for receipt in &self.elevation {
            if verified(&project.join(receipt.tile.relative_path()), &receipt.raw)?.is_none() {
                return Ok(None);
            }
        }
        let Some(bytes) = verified(&project.join(GRAPH_CACHE), &self.graph)? else {
            return Ok(None);
        };
        let Ok(graph) = decode_graph(&bytes) else {
            return Ok(None);
        };
        if graph.vertices.len() != self.summary.vertices || graph.edges.len() != self.summary.edges
        {
            return Ok(None);
        }
        Ok(Some(IndexedCorpus {
            summary: self.summary,
            graph,
            parking,
        }))
    }
}
