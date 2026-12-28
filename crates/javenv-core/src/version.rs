use std::{cmp::Ordering, fmt::Display, str::FromStr};

use crate::ParseError;

/// Behavior shared by Java and build tool versions.
pub trait Version:
    Clone + Ord + Display + FromStr<Err = ParseError> + Send + Sync + 'static
{
    /// Whether `lts` is a meaningful requirement for this kind of version.
    const HAS_LTS: bool;

    /// Numeric components, without trailing zeros.
    fn numbers(&self) -> &[u32];

    fn is_prerelease(&self) -> bool;

    /// Whether `candidate` is the version the user named in full.
    fn names(&self, candidate: &Self) -> bool;

    /// Adjusts the numbers of a partial version, such as `1.8` for Java 8.
    fn normalize_partial(numbers: Vec<u32>) -> Vec<u32> {
        numbers
    }

    fn major(&self) -> u32 {
        self.numbers()[0]
    }
}

/// Parses `1.2.3`. Signs, spaces and empty components are rejected.
pub(crate) fn parse_numbers(input: &str) -> Result<Vec<u32>, &'static str> {
    input
        .split('.')
        .map(|part| {
            if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
                return Err("expected numbers separated by dots");
            }
            part.parse().map_err(|_| "number is too large")
        })
        .collect()
}

pub(crate) fn trim_zeros(mut numbers: Vec<u32>) -> Vec<u32> {
    while numbers.len() > 1 && numbers.last() == Some(&0) {
        numbers.pop();
    }
    numbers
}

/// Orders digit-only identifiers by value and before any other identifier.
pub(crate) fn cmp_identifier(a: &str, b: &str) -> Ordering {
    let numeric = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    match (numeric(a), numeric(b)) {
        (true, true) => {
            let (x, y) = (a.trim_start_matches('0'), b.trim_start_matches('0'));
            x.len().cmp(&y.len()).then_with(|| x.cmp(y))
        }
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        (false, false) => a.cmp(b),
    }
}
