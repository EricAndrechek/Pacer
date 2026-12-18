//! A model's many spellings, reduced to what its price depends on.
//!
//! One model arrives as `claude-haiku-4-5-20251001`, `claude-opus-5-5[1m]`,
//! `us.anthropic.claude-sonnet-5` (Bedrock) or `claude-sonnet-4-5@20250929`
//! (Vertex). Matching those as text once priced `claude-sonnet-5-5` as
//! `claude-sonnet-5` for a week, so every spelling is taken apart first and the
//! look-up is exact. The cloud and the area are kept because they change the
//! price. The same rules as the Mac app's `CanonicalModelID`.

/// Who serves the model. A plain name is Anthropic's own API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Cloud {
    Anthropic,
    Bedrock,
    Vertex,
    Foundry,
    /// A gateway nothing is known about. Its name is kept whole.
    Other,
}

impl Cloud {
    pub fn named(word: &str) -> Option<Self> {
        Some(match word {
            "anthropic" => Self::Anthropic,
            "bedrock" => Self::Bedrock,
            "vertex" => Self::Vertex,
            "foundry" => Self::Foundry,
            "other" => Self::Other,
            _ => return None,
        })
    }
}

/// Where the endpoint is, in the classes that have a price of their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Area {
    Global,
    Us,
    UsGov,
    Eu,
    Apac,
}

impl Area {
    pub fn named(word: &str) -> Option<Self> {
        Some(match word {
            "global" => Self::Global,
            "us" => Self::Us,
            "us-gov" => Self::UsGov,
            "eu" => Self::Eu,
            "apac" => Self::Apac,
            _ => return None,
        })
    }

    /// Where a request asked its data to stay. `None` for a word not known here
    /// (`not_available` is common), which leaves the price the name itself says
    /// and never adds a guessed premium.
    pub fn of_residency(word: &str) -> Option<Self> {
        match word.to_ascii_lowercase().as_str() {
            "global" | "" => Some(Self::Global),
            "us" => Some(Self::Us),
            "eu" => Some(Self::Eu),
            _ => None,
        }
    }

    fn of_aws_region(region: &str) -> Self {
        [
            ("us-gov", Self::UsGov),
            ("us-", Self::Us),
            ("eu-", Self::Eu),
            ("ap-", Self::Apac),
        ]
        .into_iter()
        .find(|(start, _)| region.starts_with(start))
        .map_or(Self::Global, |(_, area)| area)
    }
}

const BEDROCK_AREAS: [(&str, Area); 7] = [
    ("us-gov.", Area::UsGov),
    ("global.", Area::Global),
    ("apac.", Area::Apac),
    ("us.", Area::Us),
    ("eu.", Area::Eu),
    ("jp.", Area::Apac),
    ("au.", Area::Apac),
];

/// One model as one cloud sells it in one area.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct Offer {
    /// Lowercase, without prefixes, dates and suffixes: `claude-haiku-4-5`.
    pub model: String,
    pub cloud: Cloud,
    pub area: Area,
}

impl Offer {
    /// Never fails: a name it cannot take apart is kept as it is, and then has no
    /// price unless the list has that very name.
    pub fn parse(name: &str) -> Self {
        let name = name.trim().to_lowercase();
        // `[1m]`: the long context window. What it costs depends on the size of
        // each prompt, not on the suffix.
        let mut name = name.split('[').next().unwrap_or_default();
        let mut cloud = Cloud::Anthropic;
        let mut area = Area::Global;

        if let Some(rest) = name.strip_prefix("anthropic/") {
            name = rest;
        } else if let Some(rest) = name.strip_prefix("vertex_ai/") {
            (cloud, name) = (Cloud::Vertex, rest);
        } else if let Some(rest) = name.strip_prefix("azure_ai/") {
            (cloud, name) = (Cloud::Foundry, rest);
        } else if let Some(rest) = name.strip_prefix("bedrock/") {
            (cloud, name) = (Cloud::Bedrock, rest);
            if let Some((region, rest)) = name.split_once('/') {
                (area, name) = (Area::of_aws_region(region), rest);
            }
        }
        if name.contains('/') {
            return Self {
                model: name.to_owned(),
                cloud: Cloud::Other,
                area: Area::Global,
            };
        }

        for (prefix, its_area) in BEDROCK_AREAS {
            let rest = name.strip_prefix(prefix);
            if let Some(rest) = rest.and_then(|rest| rest.strip_prefix("anthropic.")) {
                (cloud, area, name) = (Cloud::Bedrock, its_area, rest);
                break;
            }
        }
        if let Some(rest) = name.strip_prefix("anthropic.") {
            (cloud, name) = (Cloud::Bedrock, rest);
        }
        if let Some((before, _)) = name.split_once('@') {
            if cloud == Cloud::Anthropic {
                cloud = Cloud::Vertex;
            }
            name = before;
        }
        if let Some(before) = without_bedrock_version(name) {
            if cloud == Cloud::Anthropic {
                cloud = Cloud::Bedrock;
            }
            name = before;
        }
        Self {
            model: without_date(name).to_owned(),
            cloud,
            area,
        }
    }
}

/// `…-v1:0`, `…-v2`
fn without_bedrock_version(name: &str) -> Option<&str> {
    let (before, version) = name.rsplit_once("-v")?;
    let (major, minor) = version.split_once(':').unwrap_or((version, "0"));
    (digits(major) && digits(minor)).then_some(before)
}

/// `…-20251001`. Exactly eight digits, so the `5` of `-4-5` is never taken for one.
fn without_date(name: &str) -> &str {
    match name.rsplit_once('-') {
        Some((before, date)) if date.len() == 8 && digits(date) => before,
        _ => name,
    }
}

fn digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}
