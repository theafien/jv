use std::{cmp::Ordering, fmt, str::FromStr};

use crate::{
    ParseError, Version,
    version::{cmp_identifier, parse_numbers, trim_zeros},
};

/// A Maven or Gradle version, such as `3.9.16`, `4.0.0-rc-7` or `8.0-milestone-3`.
///
/// It is displayed exactly as published, because download URLs depend on it:
/// `8.0` and `8.0.0` compare as equal but are not interchangeable in a URL.
#[derive(Debug, Clone)]
pub struct ToolVersion {
    text: String,
    numbers: Vec<u32>,
    qualifier: Option<Qualifier>,
}

#[derive(Debug, Clone)]
struct Qualifier {
    stage: Stage,
    /// What follows the stage name, such as `7` in `rc-7`.
    rest: String,
}

/// Release stages, from the least to the most mature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Stage {
    /// Nightlies and anything else we do not recognize.
    Other,
    Alpha,
    Beta,
    Milestone,
    Candidate,
    Snapshot,
}

impl Qualifier {
    fn parse(text: &str) -> Result<Self, &'static str> {
        let valid = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'+');
        if text.is_empty() || !text.bytes().all(valid) {
            return Err("unexpected text after the version number");
        }
        let text = text.to_ascii_lowercase();
        let end = text
            .find(|c: char| !c.is_ascii_alphabetic())
            .unwrap_or(text.len());
        let (name, rest) = text.split_at(end);
        let stage = match name {
            "alpha" => Stage::Alpha,
            "beta" => Stage::Beta,
            "milestone" | "m" => Stage::Milestone,
            "rc" | "cr" => Stage::Candidate,
            "snapshot" => Stage::Snapshot,
            _ => {
                return Ok(Self {
                    stage: Stage::Other,
                    rest: text,
                });
            }
        };
        Ok(Self {
            stage,
            rest: rest.trim_start_matches(['-', '.']).to_owned(),
        })
    }
}

impl Ord for Qualifier {
    fn cmp(&self, other: &Self) -> Ordering {
        // Split `8a` so that `milestone-8a` falls between 8 and 9.
        let split = |q: &Self| {
            let end = q
                .rest
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(q.rest.len());
            let (number, suffix) = q.rest.split_at(end);
            (number.to_owned(), suffix.to_owned())
        };
        let ((a, a_suffix), (b, b_suffix)) = (split(self), split(other));
        self.stage
            .cmp(&other.stage)
            .then_with(|| cmp_identifier(&a, &b))
            .then_with(|| a_suffix.cmp(&b_suffix))
    }
}

impl PartialOrd for Qualifier {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Qualifier {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Qualifier {}

impl FromStr for ToolVersion {
    type Err = ParseError;

    fn from_str(input: &str) -> Result<Self, ParseError> {
        let error = |reason| ParseError::new("version", input, reason);
        let (numbers, qualifier) = match input.split_once('-') {
            Some((numbers, qualifier)) => (numbers, Some(qualifier)),
            None => (input, None),
        };
        Ok(Self {
            text: input.to_owned(),
            numbers: trim_zeros(parse_numbers(numbers).map_err(error)?),
            qualifier: qualifier.map(Qualifier::parse).transpose().map_err(error)?,
        })
    }
}

impl fmt::Display for ToolVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl Version for ToolVersion {
    const HAS_LTS: bool = false;

    fn numbers(&self) -> &[u32] {
        &self.numbers
    }

    fn is_prerelease(&self) -> bool {
        self.qualifier.is_some()
    }

    fn names(&self, candidate: &Self) -> bool {
        self == candidate
    }
}

impl Ord for ToolVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        self.numbers
            .cmp(&other.numbers)
            .then_with(|| match (&self.qualifier, &other.qualifier) {
                (Some(a), Some(b)) => a.cmp(b),
                // A pre-release comes before the release itself.
                (a, b) => b.is_some().cmp(&a.is_some()),
            })
    }
}

impl PartialOrd for ToolVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for ToolVersion {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for ToolVersion {}
