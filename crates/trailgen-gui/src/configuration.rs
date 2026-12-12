use brass_poolrooms::chrome::FontScale;
use eternalist_apps::configuration::Configuration as ConfigurationContract;
use eternalist_apps::settings::SettingSpec;
use serde::{Deserialize, Serialize};
use trailgen_core::HikingModel;

const DEFAULT_BASE_PACE_KMH: f64 = 5.0;
pub const MIN_BASE_PACE_KMH: f64 = 0.5;
pub const MAX_BASE_PACE_KMH: f64 = 15.0;
pub const BASE_PACE_SETTING: SettingSpec = SettingSpec::new(
    "base_pace_kmh",
    "BASE PACE",
    "Calibrate moving-time estimates in kilometres per hour.",
);

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(try_from = "f64")]
pub struct BasePace(f64);

impl Default for BasePace {
    fn default() -> Self {
        Self(DEFAULT_BASE_PACE_KMH)
    }
}

impl TryFrom<f64> for BasePace {
    type Error = String;

    fn try_from(kmh: f64) -> Result<Self, Self::Error> {
        (MIN_BASE_PACE_KMH..=MAX_BASE_PACE_KMH)
            .contains(&kmh)
            .then_some(Self(kmh))
            .ok_or_else(|| {
                format!("base_pace_kmh must be between {MIN_BASE_PACE_KMH} and {MAX_BASE_PACE_KMH}")
            })
    }
}

impl BasePace {
    #[must_use]
    pub const fn kmh(self) -> f64 {
        self.0
    }

    #[must_use]
    pub fn from_control(kmh: f64) -> Option<Self> {
        Self::try_from((kmh * 10.0).round() / 10.0).ok()
    }

    /// Project a population Wood estimate into the user's clock.
    #[must_use]
    pub fn moving_time_s(self, population_seconds: f64) -> f64 {
        population_seconds * HikingModel::reference_flat_speed_kmh() / self.0
    }

    /// Convert a user-facing duration back into the population clock used by
    /// the graph's precomputed traversal estimates.
    #[must_use]
    pub fn population_time_s(self, personal_seconds: f64) -> f64 {
        personal_seconds * self.0 / HikingModel::reference_flat_speed_kmh()
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Configuration {
    base_pace_kmh: BasePace,
    font_scale: FontScale,
}

impl Default for Configuration {
    fn default() -> Self {
        Self {
            base_pace_kmh: BasePace::default(),
            font_scale: FontScale::Standard,
        }
    }
}

impl Configuration {
    #[must_use]
    pub const fn base_pace(&self) -> BasePace {
        self.base_pace_kmh
    }

    #[must_use]
    pub const fn font_scale(&self) -> FontScale {
        self.font_scale
    }

    pub const fn set_base_pace(&mut self, pace: BasePace) {
        self.base_pace_kmh = pace;
    }

    pub const fn set_font_scale(&mut self, scale: FontScale) {
        self.font_scale = scale;
    }
}

impl ConfigurationContract for Configuration {}
