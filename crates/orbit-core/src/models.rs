//! The app's fixed OpenAI catalog. User preferences live in Settings, not here.
//! Capability sources and refresh procedure: .agents/skills/update-openai-models/SKILL.md.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Model {
    pub id: &'static str,
    pub family: &'static str,
    pub name: &'static str,
    pub efforts: &'static [&'static str],
    pub audio_input: bool,
    pub supports_fast: bool,
}

impl Model {
    pub fn reconcile_options(self, effort: &mut String, fast: &mut bool, fallback_effort: &str) {
        if !self.efforts.contains(&effort.as_str()) {
            *effort = self.preferred_effort(fallback_effort).into();
        }
        *fast &= self.supports_fast;
    }

    pub(crate) fn preferred_effort(self, preferred: &str) -> &'static str {
        self.efforts
            .iter()
            .copied()
            .find(|&effort| effort == preferred)
            .unwrap_or(self.efforts[0])
    }
}

impl std::fmt::Display for Model {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name)
    }
}

/// A reasoning selection, not a value for the provider's reasoning.effort field.
pub const PERSISTENT: &str = "persistent";

/// Codex subscription inference uses "disabled", including in configuration updates.
pub(crate) fn provider_effort(selection: &str) -> &str {
    match selection {
        PERSISTENT => "disabled",
        effort => effort,
    }
}

const ASTRA_EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max", PERSISTENT];
const STANDARD_EFFORTS: &[&str] = &["low", "medium", "high", "xhigh", "max"];
const EFFORTS_WITH_NONE: &[&str] = &["none", "low", "medium", "high", "xhigh", "max"];

pub const ASTRA: Model = Model {
    id: "gpt-6.3-astra",
    family: "astra",
    name: "Astra",
    supports_fast: true,
    audio_input: true,
    efforts: ASTRA_EFFORTS,
};
pub const SOL: Model = Model {
    id: "gpt-6.2-sol",
    family: "sol",
    name: "Sol",
    supports_fast: true,
    audio_input: false,
    efforts: STANDARD_EFFORTS,
};
pub const TERRA: Model = Model {
    id: "gpt-6.1-terra",
    family: "terra",
    name: "Terra",
    supports_fast: true,
    audio_input: false,
    efforts: EFFORTS_WITH_NONE,
};
pub const LUNA: Model = Model {
    id: "gpt-6-luna",
    family: "luna",
    name: "Luna",
    supports_fast: true,
    audio_input: false,
    efforts: EFFORTS_WITH_NONE,
};

pub const DEFAULT_MODEL: &str = SOL.id;
pub const MODELS: &[Model] = &[ASTRA, SOL, TERRA, LUNA];

pub fn model(id: &str) -> Option<&'static Model> {
    MODELS.iter().find(|model| model.id == id)
}

/// Resolve a persisted provider ID, never a request ID. Only general-purpose
/// gpt-<version>-<family> IDs follow the family across catalog updates.
pub(crate) fn saved_model(id: &str) -> Option<&'static Model> {
    model(id).or_else(|| {
        let (version, family) = id.strip_prefix("gpt-")?.split_once('-')?;
        if version
            .split('.')
            .any(|part| part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()))
        {
            return None;
        }
        MODELS.iter().find(|m| m.family == family)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upgrade_repairs_only_unsupported_options() {
        let replacement = Model {
            efforts: &["low", "high"],
            supports_fast: false,
            ..ASTRA
        };
        for (saved, expected) in [("high", "high"), ("max", "low")] {
            let (mut effort, mut fast) = (saved.into(), true);
            replacement.reconcile_options(&mut effort, &mut fast, "medium");
            assert_eq!(effort, expected);
            assert!(!fast);
        }
    }
}
