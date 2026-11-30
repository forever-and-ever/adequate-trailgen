use crate::map::{MAP_GROUND, MAP_GROUND_SRGB, ROAD_SRGB};
use egui::Color32;
use eternalist_cartography::{
    Boundary, Disclosure, EARTH_CIRCUMFERENCE_M, FillStyle, Ink, LabelStyle, Letter, Line, Place,
    Road, Sheet, StrokeStyle, Surface, TileKey, WaterName, lon_lat,
};

pub struct TrailSheet;

impl Sheet for TrailSheet {
    fn paper(&self) -> Color32 {
        MAP_GROUND
    }

    fn fill(&self, surface: Surface, disclosure: Disclosure) -> Option<FillStyle> {
        let [r, g, b] = MAP_GROUND_SRGB;
        let color = match surface {
            Surface::Earth => [r, g, b, 255],
            Surface::ForestCanopy => [145, 170, 137, 210],
            Surface::GrassCanopy => [173, 187, 148, 175],
            Surface::ForestUse => [145, 170, 137, 205],
            Surface::GrassUse => [170, 190, 151, 185],
            Surface::Wetland => [145, 177, 165, 190],
            Surface::Farmland => [198, 192, 155, 145],
            Surface::Sand => [222, 207, 164, 220],
            Surface::Industry => [186, 169, 164, 155],
            Surface::Civic => [211, 184, 178, 135],
            Surface::Residential => [205, 199, 186, 105],
            Surface::Water => [101, 156, 181, 255],
        };
        Some(FillStyle {
            ink: Ink::Flat(color),
            onset_zoom: disclosure.min_zoom.unwrap_or(0.0) as f32,
        })
    }

    fn stroke(&self, line: Line, disclosure: Disclosure, key: TileKey) -> Option<StrokeStyle> {
        let min_zoom = disclosure.min_zoom;
        match line {
            Line::Water => Some(StrokeStyle {
                color: [71, 130, 154, 180],
                radius_points: 0.48,
                radius_world: 0.0,
                onset_zoom: min_zoom.unwrap_or(0.0) as f32,
            }),
            Line::Boundary(boundary) => {
                let (color, radius_points, fallback) = match boundary {
                    Boundary::National => ([82, 76, 66, 195], 0.72, 0.0),
                    Boundary::Regional => ([103, 94, 80, 150], 0.48, 3.0),
                    Boundary::Local => ([122, 113, 97, 105], 0.30, 6.0),
                    Boundary::Other => ([130, 121, 105, 72], 0.22, 8.0),
                };
                Some(StrokeStyle {
                    color,
                    radius_points,
                    radius_world: 0.0,
                    onset_zoom: disclosure_onset(min_zoom, fallback),
                })
            }
            Line::Road(road) => road_stroke(road, min_zoom, key),
        }
    }

    fn label(&self, letter: Letter, disclosure: Disclosure) -> Option<LabelStyle> {
        let min_zoom = disclosure.min_zoom;
        let style = match letter {
            Letter::Road(road) => return road_label(road, min_zoom),
            Letter::Place(place) => place_label(place, disclosure),
            Letter::Peak => landmark(620, 11.4, 9.75, min_zoom),
            Letter::Water(water) => match water {
                WaterName::Lake => landmark(650, 11.8, 9.5, min_zoom),
                WaterName::Pond => landmark(760, 10.8, 11.25, min_zoom),
                WaterName::Water => landmark(700, 11.2, 10.5, min_zoom),
            },
        };
        Some(style)
    }
}

fn road_stroke(road: Road, min_zoom: Option<f64>, key: TileKey) -> Option<StrokeStyle> {
    let (color, radius_points, width_m, fallback) = match road {
        Road::Motorway => (road_ink(235), 1.40, 11.5, 4.0),
        Road::MotorwayLink | Road::TrunkLink => (road_ink(220), 1.05, 7.0, 7.0),
        Road::Primary => (road_ink(220), 1.15, 10.0, 7.0),
        Road::PrimaryLink => (road_ink(210), 0.95, 6.5, 8.0),
        Road::SecondaryLink => (road_ink(205), 0.90, 6.0, 9.0),
        Road::Tertiary => (road_ink(210), 0.96, 8.0, 9.0),
        Road::TertiaryLink => (road_ink(195), 0.82, 5.5, 10.0),
        Road::Residential => (road_ink(170), 0.72, 7.0, 10.5),
        Road::LivingStreet => (road_ink(165), 0.68, 6.0, 10.5),
        Road::Service => (road_ink(132), 0.50, 4.5, 11.5),
        Road::Alley => (road_ink(120), 0.44, 3.0, 12.0),
        Road::Rail => ([104, 101, 94, 62], 0.15, 0.0, 9.0),
        Road::Ferry => ([74, 129, 150, 60], 0.14, 0.0, 8.0),
        Road::Highway | Road::Trunk => (road_ink(230), 1.25, 11.0, 5.0),
        Road::Major | Road::Secondary => (road_ink(215), 1.05, 9.0, 8.0),
        Road::Minor => (road_ink(165), 0.70, 7.0, 10.5),
        // The routable corpus owns pedestrian geometry and its disclosure.
        Road::NamedPath | Road::Path | Road::Aeroway => return None,
    };
    let onset_zoom = disclosure_onset(min_zoom, fallback);
    (f32::from(key.zoom) + 1.0 >= onset_zoom).then(|| {
        let side = f64::from(1_u32 << key.zoom);
        let [_, lat] = lon_lat([0.5, (f64::from(key.y) + 0.5) / side]);
        StrokeStyle {
            color,
            radius_points,
            radius_world: (width_m * 0.5 / (EARTH_CIRCUMFERENCE_M * lat.to_radians().cos())) as f32,
            onset_zoom,
        }
    })
}

const fn road_ink(alpha: u8) -> [u8; 4] {
    let [r, g, b] = ROAD_SRGB;
    [r, g, b, alpha]
}

fn road_label(road: Road, min_zoom: Option<f64>) -> Option<LabelStyle> {
    let (rank, size, fallback) = match road {
        Road::Motorway => (760, 10.8, 7.0),
        Road::Trunk | Road::TrunkLink => (780, 10.6, 8.0),
        Road::Primary | Road::PrimaryLink => (800, 10.4, 9.0),
        Road::Secondary | Road::SecondaryLink => (820, 10.2, 10.0),
        Road::Tertiary | Road::TertiaryLink => (840, 10.0, 11.0),
        Road::Residential => (900, 9.6, 13.0),
        Road::Service => (960, 9.2, 14.0),
        Road::Highway | Road::MotorwayLink | Road::Major => (850, 10.0, 10.0),
        Road::LivingStreet | Road::Alley | Road::Minor => (980, 9.2, 14.0),
        Road::NamedPath | Road::Path | Road::Rail | Road::Ferry | Road::Aeroway => return None,
    };
    Some(LabelStyle {
        rank,
        size,
        onset_zoom: disclosure_onset(min_zoom, fallback),
    })
}

fn place_label(place: Place, disclosure: Disclosure) -> LabelStyle {
    let population = disclosure.population_rank.unwrap_or(0.0).clamp(0.0, 18.0);
    let scarcity = (18.0 - population).round() as u16;
    let (base, size, fallback) = match place {
        Place::Country => (0, 15.0, 1.0),
        Place::State => (40, 13.0, 3.0),
        Place::Region => (50, 12.5, 4.0),
        Place::City => (
            100,
            population.mul_add(0.22, 10.4),
            population.mul_add(-0.48, 11.5).clamp(3.0, 10.0),
        ),
        Place::Town => (
            220,
            population.mul_add(0.16, 9.6),
            population.mul_add(-0.34, 13.0).clamp(7.0, 11.5),
        ),
        Place::Village => (
            340,
            population.mul_add(0.11, 9.2),
            population.mul_add(-0.25, 13.5).clamp(9.0, 12.0),
        ),
        Place::Hamlet => (
            460,
            population.mul_add(0.07, 8.7),
            population.mul_add(-0.20, 14.0).clamp(10.5, 12.0),
        ),
        Place::Macrohood => (560, 9.5, 10.0),
        Place::Suburb => (620, 9.2, 10.5),
        Place::Neighbourhood => (700, 8.8, 11.5),
    };
    LabelStyle {
        rank: base + scarcity.saturating_mul(4),
        size: size as f32,
        onset_zoom: disclosure_onset(disclosure.min_zoom, fallback),
    }
}

fn landmark(rank: u16, size: f32, onset: f64, min_zoom: Option<f64>) -> LabelStyle {
    LabelStyle {
        rank,
        size,
        onset_zoom: disclosure_onset(min_zoom.map(|zoom| zoom - 1.25), onset - 0.5),
    }
}

fn disclosure_onset(provider: Option<f64>, style: f64) -> f32 {
    provider.unwrap_or(style).max(style) as f32
}
