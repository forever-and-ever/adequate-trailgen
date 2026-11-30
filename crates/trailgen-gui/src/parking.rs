use crate::map::world_from_coord;
use eternalist_cartography::{Frame, SourceLevel, TileKey, annotation::Marker, frame_keys};
use std::{collections::HashMap, sync::Arc};
use trailgen_core::{EdgeIndex, WalkGraph};
use trailgen_data::ParkingPlace;

const TRAILHEAD_PARKING_REACH_M: f64 = 160.0;
const TRAILHEAD_PARKING_ONSET_ZOOM: f32 = 10.25;
const TRAILHEAD_PARKING_TILE_ZOOM: u8 = 13;

#[derive(Default)]
pub struct ParkingAtlas {
    tiles: HashMap<TileKey, Arc<[TrailheadParking]>>,
}

#[derive(Clone)]
struct TrailheadParking {
    world: [f64; 2],
    name: Option<Arc<str>>,
}

impl ParkingAtlas {
    pub fn forge(places: &[ParkingPlace], trails: &WalkGraph, index: &EdgeIndex) -> Self {
        let mut tiles = HashMap::<TileKey, Vec<TrailheadParking>>::new();
        for place in places
            .iter()
            .filter(|place| abuts_trail(trails, index, place.coord))
        {
            let world = world_from_coord(place.coord);
            tiles
                .entry(parking_tile(world))
                .or_default()
                .push(TrailheadParking {
                    world,
                    name: place.name.as_deref().map(Arc::from),
                });
        }
        Self {
            tiles: tiles
                .into_iter()
                .map(|(key, mut places)| {
                    places.sort_unstable_by(|left, right| {
                        left.world[1]
                            .total_cmp(&right.world[1])
                            .then_with(|| left.world[0].total_cmp(&right.world[0]))
                            .then_with(|| left.name.cmp(&right.name))
                    });
                    places.dedup_by(|left, right| {
                        left.world[0].to_bits() == right.world[0].to_bits()
                            && left.world[1].to_bits() == right.world[1].to_bits()
                            && left.name == right.name
                    });
                    (key, places.into())
                })
                .collect(),
        }
    }

    pub fn visible(&self, frame: Frame) -> Vec<Marker<'_>> {
        if frame.camera.zoom.get() <= f64::from(TRAILHEAD_PARKING_ONSET_ZOOM) {
            return Vec::new();
        }
        frame_keys(frame, SourceLevel::new(TRAILHEAD_PARKING_TILE_ZOOM), 1)
            .into_iter()
            .filter_map(|key| self.tiles.get(&key))
            .flat_map(|places| places.iter())
            .map(|parking| Marker {
                world: parking.world,
                name: parking.name.as_deref(),
                onset_zoom: TRAILHEAD_PARKING_ONSET_ZOOM,
            })
            .collect()
    }
}

fn parking_tile(world: [f64; 2]) -> TileKey {
    let side = 1_u32 << TRAILHEAD_PARKING_TILE_ZOOM;
    let coordinate = |value: f64| {
        (value * f64::from(side))
            .floor()
            .clamp(0.0, f64::from(side - 1)) as u32
    };
    TileKey {
        zoom: TRAILHEAD_PARKING_TILE_ZOOM,
        x: coordinate(world[0]),
        y: coordinate(world[1]),
    }
}

fn abuts_trail(trails: &WalkGraph, index: &EdgeIndex, parking: trailgen_core::Coord) -> bool {
    index
        .project(trails, parking)
        .is_some_and(|projection| projection.distance_m <= TRAILHEAD_PARKING_REACH_M)
}
