

// ------------------------------------------------------------------ wizard

/// Onboarding steps, identical in the desktop CLI, the web/PWA wizard and
/// the native phone shells. Order is the order Jeff specified: postcode
/// (weather) first, then house, heating, people, tariff, review.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WizardStep {
    Postcode,
    House,
    WallsInsulation,
    Heating,
    PeoplePets,
    Tariff,
    SmartMeter,
    SensorsOptional,
    Review,
}

impl WizardStep {
    pub fn all() -> [WizardStep; 9] {
        [
            WizardStep::Postcode,
            WizardStep::House,
            WizardStep::WallsInsulation,
            WizardStep::Heating,
            WizardStep::PeoplePets,
            WizardStep::Tariff,
            WizardStep::SmartMeter,
            WizardStep::SensorsOptional,
            WizardStep::Review,
        ]
    }
    pub fn title(self) -> &'static str {
        match self {
            WizardStep::Postcode => "Where is the house?",
            WizardStep::House => "The house",
            WizardStep::WallsInsulation => "Walls and insulation",
            WizardStep::Heating => "Heating",
            WizardStep::PeoplePets => "People and pets",
            WizardStep::Tariff => "Energy tariff",
            WizardStep::SmartMeter => "Smart meter (optional)",
            WizardStep::SensorsOptional => "Temperature sensors (optional)",
            WizardStep::Review => "Check and start learning",
        }
    }
    pub fn help(self) -> &'static str {
        match self {
            WizardStep::Postcode => {
                "Your postcode sets the weather forecast for your house. It stays on this device; only map coordinates go to the weather service."
            }
            WizardStep::House => "Type, age and size give a first estimate of heat loss.",
            WizardStep::WallsInsulation => {
                "Solid walls, cavity walls and insulation change heat loss a lot. Best guess is fine — the app measures the real figure."
            }
            WizardStep::Heating => "What heats the house, and how is it controlled now?",
            WizardStep::PeoplePets => {
                "Comfort temperature, night and away settings, and whether a pet is home alone (shallower setback)."
            }
            WizardStep::Tariff => {
                "From a recent bill — flat rate or cheap overnight hours (Economy 7 style) — or use the UK price-cap average for now and edit later in Settings. The standing charge is included in every £ figure."
            }
            WizardStep::SmartMeter => {
                "Connect your Bright account and half-hourly meter data arrive automatically — that is how the house learns itself. Your login stays on this device and is sent only to Bright over HTTPS. No Bright account? Skip this and import a CSV later instead."
            }
            WizardStep::SensorsOptional => {
                "Room sensors speed up learning. None is fine — it just takes longer, and the app says so."
            }
            WizardStep::Review => {
                "Advisory only for the first 1–2 weeks. Nothing controls your heating until you switch that on."
            }
        }
    }
    pub fn next(self) -> Option<WizardStep> {
        let all = Self::all();
        all.iter()
            .position(|s| *s == self)
            .and_then(|i| all.get(i + 1).copied())
    }
}

