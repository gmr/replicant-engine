//! Strict, versioned seeds and an explicit model-visible projection.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub const MAPPING_VERSION: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub enum SeedError {
    #[error("invalid seed TOML: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("invalid seed: {0}")]
    Invalid(String),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SeedInput {
    schema_version: u32,
    name: String,
    seed_prompt: String,
    core_values: Vec<String>,
    #[serde(default)]
    personality: PersonalityInput,
    drives: Drives,
    mood: Mood,
    #[serde(default)]
    memory: Memory,
    #[serde(default)]
    sleep: SleepInput,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct PersonalityInput {
    #[serde(rename = "type")]
    type_code: Option<String>,
    extraversion: Option<f64>,
    intuition: Option<f64>,
    thinking: Option<f64>,
    judging: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Personality {
    pub mapping_version: u32,
    pub coordinates: [f64; 4],
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Drives {
    pub curiosity: f64,
    pub connection: f64,
    pub mastery: f64,
    pub expression: f64,
    pub autonomy: f64,
    pub rest: f64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Mood {
    pub baseline_valence: f64,
    pub baseline_arousal: f64,
    pub reactivity: f64,
    pub recovery_half_life_minutes: f64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Memory {
    #[serde(default = "default_forgetfulness")]
    pub forgetfulness: f64,
}

fn default_forgetfulness() -> f64 {
    0.5
}

impl Default for Memory {
    fn default() -> Self {
        Self { forgetfulness: 0.5 }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct SleepInput {
    timezone: Option<String>,
    preferred_bedtime: Option<String>,
    target_hours: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Sleep {
    pub timezone: String,
    pub preferred_bedtime: String,
    pub target_hours: f64,
}

/// Constructed by the host after authenticating the creator, never from seed TOML.
#[derive(Debug, Clone, Serialize)]
pub struct Creator {
    pub id: String,
    pub display_name: String,
}

/// Observer-only creation record. There is deliberately no Deserialize path that
/// could bypass validation and no Serialize implementation for model prompts.
pub struct Seed {
    original: String,
    digest: String,
    input: SeedInput,
    personality: Personality,
    sleep: Sleep,
}

#[derive(Debug, Serialize)]
pub struct VisibleIdentity<'a> {
    pub kind: &'static str,
    pub name: &'a str,
    pub creator: &'a Creator,
    pub creator_role: &'static str,
    pub core_values: &'a [String],
    pub authored_context: &'a str,
}

fn invalid(message: impl Into<String>) -> SeedError {
    SeedError::Invalid(message.into())
}

fn range(name: &str, value: f64, min: f64, max: f64) -> Result<(), SeedError> {
    if !value.is_finite() || !(min..=max).contains(&value) {
        return Err(invalid(format!(
            "{name} must be finite and in [{min}, {max}]"
        )));
    }
    Ok(())
}

impl Seed {
    /// The host supplies its IANA timezone, making defaults deterministic in tests.
    pub fn parse(source: &str, host_timezone: &str) -> Result<Self, SeedError> {
        let mut input: SeedInput = toml::from_str(source)?;
        let mut hasher = Sha256::new();
        hasher.update(source.as_bytes());
        // ponytail: no percent-decoding; add it if a path needs escaped characters.
        // file:///abs/path is absolute; file://rel/path is relative to the current directory.
        if let Some(path) = input.seed_prompt.strip_prefix("file://") {
            use std::io::Read;
            let unreadable = |e| invalid(format!("cannot read seed_prompt file {path}: {e}"));
            // The same limit as a whole seed; a device such as /dev/zero cannot stall the read.
            let mut text = String::new();
            std::fs::File::open(path)
                .map_err(unreadable)?
                .take(65537)
                .read_to_string(&mut text)
                .map_err(unreadable)?;
            if text.len() > 65536 {
                return Err(invalid(format!(
                    "seed_prompt file {path} is larger than 64 KiB"
                )));
            }
            input.seed_prompt = text;
            // The digest covers the prompt text, not only the reference to it.
            hasher.update(input.seed_prompt.as_bytes());
        }
        if input.schema_version != 1 {
            return Err(invalid("unsupported schema_version"));
        }
        if input.name.trim().is_empty()
            || input.seed_prompt.trim().is_empty()
            || input.core_values.is_empty()
            || input.core_values.iter().any(|v| v.trim().is_empty())
        {
            return Err(invalid(
                "name, seed_prompt and core_values must be nonempty",
            ));
        }
        let p = &input.personality;
        let mut signs = [0.0; 4];
        if let Some(code) = &p.type_code {
            if code.len() != 4 {
                return Err(invalid(
                    "personality.type must contain four uppercase letters",
                ));
            }
            for (i, (letter, (positive, negative))) in code
                .chars()
                .zip([('E', 'I'), ('N', 'S'), ('T', 'F'), ('J', 'P')])
                .enumerate()
            {
                signs[i] = if letter == positive {
                    1.0
                } else if letter == negative {
                    -1.0
                } else {
                    return Err(invalid("invalid personality.type"));
                };
            }
        }
        let mut coordinates = [0.0; 4];
        for (i, explicit) in [p.extraversion, p.intuition, p.thinking, p.judging]
            .into_iter()
            .enumerate()
        {
            let value = explicit.unwrap_or(signs[i] * 0.35);
            range("personality coordinate", value, -1.0, 1.0)?;
            if value * signs[i] < 0.0 {
                return Err(invalid("personality coordinate contradicts type"));
            }
            coordinates[i] = value;
        }
        let d = &input.drives;
        for value in [
            d.curiosity,
            d.connection,
            d.mastery,
            d.expression,
            d.autonomy,
            d.rest,
        ] {
            range("drive", value, 0.0, 1.0)?;
        }
        let m = &input.mood;
        range("baseline_valence", m.baseline_valence, -1.0, 1.0)?;
        range("baseline_arousal", m.baseline_arousal, 0.0, 1.0)?;
        range("reactivity", m.reactivity, 0.0, 1.0)?;
        if !m.recovery_half_life_minutes.is_finite() || m.recovery_half_life_minutes <= 0.0 {
            return Err(invalid(
                "recovery_half_life_minutes must be finite and positive",
            ));
        }
        range("forgetfulness", input.memory.forgetfulness, 0.0, 1.0)?;
        let timezone = input.sleep.timezone.as_deref().unwrap_or(host_timezone);
        timezone
            .parse::<chrono_tz::Tz>()
            .map_err(|_| invalid("invalid IANA timezone"))?;
        let bedtime = input.sleep.preferred_bedtime.as_deref().unwrap_or("23:00");
        let bytes = bedtime.as_bytes();
        if bytes.len() != 5
            || bytes[2] != b':'
            || ![bytes[0], bytes[1], bytes[3], bytes[4]]
                .iter()
                .all(u8::is_ascii_digit)
            || bedtime[..2].parse::<u8>().unwrap_or(24) >= 24
            || bedtime[3..].parse::<u8>().unwrap_or(60) >= 60
        {
            return Err(invalid("preferred_bedtime must be HH:MM"));
        }
        let hours = input.sleep.target_hours.unwrap_or(8.0);
        if !hours.is_finite() || hours <= 0.0 || hours >= 24.0 {
            return Err(invalid(
                "target_hours must be finite and between 0 and 24 exclusively",
            ));
        }
        let sleep = Sleep {
            timezone: timezone.into(),
            preferred_bedtime: bedtime.into(),
            target_hours: hours,
        };
        Ok(Self {
            original: source.into(),
            digest: format!("{:x}", hasher.finalize()),
            input,
            personality: Personality {
                mapping_version: MAPPING_VERSION,
                coordinates,
            },
            sleep,
        })
    }

    pub fn original(&self) -> &str {
        &self.original
    }
    pub fn digest(&self) -> &str {
        &self.digest
    }
    pub fn personality(&self) -> &Personality {
        &self.personality
    }
    pub fn memory(&self) -> &Memory {
        &self.input.memory
    }
    pub fn sleep(&self) -> &Sleep {
        &self.sleep
    }
    pub fn drives(&self) -> &Drives {
        &self.input.drives
    }
    pub fn mood(&self) -> &Mood {
        &self.input.mood
    }

    pub fn visible_identity<'a>(
        &'a self,
        creator: &'a Creator,
    ) -> Result<VisibleIdentity<'a>, SeedError> {
        if creator.id.trim().is_empty() || creator.display_name.trim().is_empty() {
            return Err(invalid("authenticated creator identity is required"));
        }
        Ok(VisibleIdentity {
            kind: "replicant",
            name: &self.input.name,
            creator,
            creator_role: "human creator",
            core_values: &self.input.core_values,
            authored_context: &self.input.seed_prompt,
        })
    }
}
