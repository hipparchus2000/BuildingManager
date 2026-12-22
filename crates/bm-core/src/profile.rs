

// ----------------------------------------------------------------- profile

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HouseType {
    Detached,
    SemiDetached,
    Terraced,
    Flat,
    Bungalow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgeBand {
    Pre1930, // solid walls, stone/brick — slow, leaky unless retrofitted
    From1930To1964,
    From1965To1980,
    From1981To2002,
    Post2002,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Walls {
    SolidUninsulated,
    SolidInsulated,
    CavityUnfilled,
    CavityFilled,
    ModernInsulated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Heating {
    GasBoiler,
    OilBoiler,
    HeatPump,
    StorageHeaters,
    DirectElectric,
}

impl Heating {
    /// Seasonal efficiency / COP used for cost estimates (labelled estimate).
    pub fn efficiency(self) -> f64 {
        match self {
            Heating::GasBoiler => 0.90,
            Heating::OilBoiler => 0.88,
            Heating::HeatPump => 3.0, // COP
            Heating::StorageHeaters => 0.95,
            Heating::DirectElectric => 1.0,
        }
    }
    /// Typical whole-house output (W) used for pre-heat estimates until
    /// learning measures the real response. Labelled estimate in the UI.
    pub fn typical_output_watts(self) -> f64 {
        match self {
            Heating::GasBoiler | Heating::OilBoiler => 18_000.0,
            Heating::HeatPump => 8_000.0, // slower warm-up: shallow setback
            Heating::StorageHeaters | Heating::DirectElectric => 6_000.0,
        }
    }
    pub fn fuel_name(self) -> &'static str {
        match self {
            Heating::GasBoiler => "gas",
            Heating::OilBoiler => "oil",
            Heating::HeatPump | Heating::StorageHeaters | Heating::DirectElectric => "electricity",
        }
    }
}

