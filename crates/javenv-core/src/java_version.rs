use std::{cmp::Ordering, fmt, str::FromStr};

use crate::{
    ParseError, Version,
    version::{cmp_identifier, parse_numbers, trim_zeros},
};

/// A Java version, following the scheme and ordering of `java.lang.Runtime.Version`.
///
/// Java versions are not SemVer: `21.0.13.1+2` has four components. The older
/// `8u514-b01` and `1.8.0_514-b01` forms are read as `8.0.514+1`.
#[derive(Debug, Clone)]
pub struct JavaVersion {
    numbers: Vec<u32>,
    pre: Option<String>,
    /// Usually one number, but Temurin has also published `17.0.9+9.1`.
    build: Option<Vec<u32>>,
    optional: Option<String>,
}

impl JavaVersion {
    fn parse(input: &str) -> Result<Self, &'static str> {
        let text = input
            .strip_prefix("jdk-")
            .or_else(|| input.strip_prefix("jdk"))
            .unwrap_or(input);
        if let Some((major, rest)) = text.split_once('u') {
            // Not every `u` marks an update: `22-valhalla` has one too.
            if major.bytes().all(|b| b.is_ascii_digit()) {
                return Self::parse_legacy(major, rest);
            }
        }
        if let Some((major, rest)) = text
            .strip_prefix("1.")
            .and_then(|rest| rest.split_once(".0_"))
        {
            return Self::parse_legacy(major, rest);
        }
        Self::parse_modern(text)
    }

    /// Parses the `514-b01` part of `8u514-b01`.
    fn parse_legacy(major: &str, rest: &str) -> Result<Self, &'static str> {
        let (update, suffix) = match rest.split_once('-') {
            Some((update, suffix)) => (update, Some(suffix)),
            None => (rest, None),
        };
        let mut numbers = parse_numbers(major)?;
        numbers.push(0);
        numbers.extend(parse_numbers(update)?);

        let (mut pre, mut build) = (None, None);
        for part in suffix.into_iter().flat_map(|s| s.split('-')) {
            if let Some(number) = part.strip_prefix('b').filter(|_| build.is_none()) {
                build = Some(parse_build(number)?);
            } else if pre.is_none() && build.is_none() {
                pre = Some(identifier(part, false)?);
            } else {
                return Err("unexpected text after the build number");
            }
        }
        Ok(Self {
            numbers: trim_zeros(numbers),
            pre,
            build,
            optional: None,
        })
    }

    /// `$VNUM(-$PRE)?(\+$BUILD)?(-$OPT)?`, or `$VNUM+-$OPT`.
    fn parse_modern(text: &str) -> Result<Self, &'static str> {
        let end = text.find(['-', '+']).unwrap_or(text.len());
        let (numbers, suffix) = text.split_at(end);
        let numbers = parse_numbers(numbers)?;
        if numbers[0] == 0 {
            return Err("the first number cannot be zero");
        }

        let (pre, build, optional) = match suffix.split_once('+') {
            Some((pre, after)) => {
                let (build, optional) = match after.split_once('-') {
                    Some((build, optional)) => (build, Some(optional)),
                    None => (after, None),
                };
                let build = match (build, optional) {
                    ("", Some(_)) if pre.is_empty() => None,
                    _ => Some(parse_build(build)?),
                };
                (pre.strip_prefix('-'), build, optional)
            }
            None => match suffix.strip_prefix('-') {
                Some(rest) => match rest.split_once('-') {
                    Some((pre, optional)) => (Some(pre), None, Some(optional)),
                    None => (Some(rest), None, None),
                },
                None => (None, None, None),
            },
        };
        Ok(Self {
            numbers: trim_zeros(numbers),
            pre: pre.map(|s| identifier(s, false)).transpose()?,
            build,
            optional: optional.map(|s| identifier(s, true)).transpose()?,
        })
    }
}

fn parse_build(text: &str) -> Result<Vec<u32>, &'static str> {
    parse_numbers(text).map_err(|_| "the build must be a number")
}

fn identifier(text: &str, punctuation: bool) -> Result<String, &'static str> {
    let valid = |b: u8| b.is_ascii_alphanumeric() || (punctuation && matches!(b, b'-' | b'.'));
    if text.is_empty() || !text.bytes().all(valid) {
        return Err("unexpected text after the version number");
    }
    Ok(text.to_owned())
}

impl FromStr for JavaVersion {
    type Err = ParseError;

    fn from_str(input: &str) -> Result<Self, ParseError> {
        Self::parse(input).map_err(|reason| ParseError::new("Java version", input, reason))
    }
}

impl fmt::Display for JavaVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, number) in self.numbers.iter().enumerate() {
            if i > 0 {
                f.write_str(".")?;
            }
            write!(f, "{number}")?;
        }
        if let Some(pre) = &self.pre {
            write!(f, "-{pre}")?;
        }
        if let Some(build) = &self.build {
            let build: Vec<_> = build.iter().map(u32::to_string).collect();
            write!(f, "+{}", build.join("."))?;
        }
        if let Some(optional) = &self.optional {
            if self.pre.is_none() && self.build.is_none() {
                f.write_str("+")?;
            }
            write!(f, "-{optional}")?;
        }
        Ok(())
    }
}

impl Version for JavaVersion {
    const HAS_LTS: bool = true;

    fn numbers(&self) -> &[u32] {
        &self.numbers
    }

    fn is_prerelease(&self) -> bool {
        // Temurin early access builds look like `28+29-ea-beta`.
        let early = |s: &String| {
            s.split(['-', '.'])
                .any(|part| matches!(part, "ea" | "beta"))
        };
        self.pre.is_some() || self.optional.as_ref().is_some_and(early)
    }

    /// Build and optional text only need to match when they were given.
    fn names(&self, candidate: &Self) -> bool {
        // `28-ea` names any early access build, also those written `28+29-ea-beta`.
        let any_early = self.pre.as_deref() == Some("ea") && candidate.is_prerelease();
        self.numbers == candidate.numbers
            && (self.pre == candidate.pre || any_early)
            && self.is_prerelease() == candidate.is_prerelease()
            && (self.build.is_none() || self.build == candidate.build)
            && (self.optional.is_none() || self.optional == candidate.optional)
    }

    fn normalize_partial(mut numbers: Vec<u32>) -> Vec<u32> {
        if numbers.len() > 1 && numbers[0] == 1 {
            numbers.remove(0);
        }
        numbers
    }
}

impl Ord for JavaVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        self.numbers
            .cmp(&other.numbers)
            .then_with(|| match (&self.pre, &other.pre) {
                (Some(a), Some(b)) => cmp_identifier(a, b),
                // A pre-release comes before the release itself.
                (a, b) => b.is_some().cmp(&a.is_some()),
            })
            .then_with(|| self.build.cmp(&other.build))
            .then_with(|| self.optional.cmp(&other.optional))
    }
}

impl PartialOrd for JavaVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for JavaVersion {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for JavaVersion {}
