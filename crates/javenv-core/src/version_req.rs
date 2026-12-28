use std::{cmp::Ordering, fmt, str::FromStr};

use crate::{ParseError, Version, version::parse_numbers};

/// A version requirement, as written in `jv.toml` or on the command line.
///
/// - `latest`, and `lts` for Java
/// - `21` or `21.0.13`: the newest release that starts with those numbers
/// - `>=17,<22`: every comparator must match
/// - `21.0.13.1+2`, `8u514` or `4.0.0-rc-7`: that version
///
/// Pre-releases are only selected when named in full.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionReq<V>(Kind<V>);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Kind<V> {
    Latest,
    Lts,
    Range(Vec<Comparator>),
    Exact(V),
}

/// Compares only as many numbers as were written, so `<=21` accepts `21.0.13`
/// and `>21` does not.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Comparator {
    op: Op,
    numbers: Vec<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Equal,
    Greater,
    GreaterEqual,
    Less,
    LessEqual,
}

impl Op {
    /// Longer symbols come first so that `>=` is not read as `>`.
    const SYMBOLS: [(&str, Self); 5] = [
        (">=", Self::GreaterEqual),
        ("<=", Self::LessEqual),
        (">", Self::Greater),
        ("<", Self::Less),
        ("=", Self::Equal),
    ];
}

impl Comparator {
    fn matches(&self, version: &[u32]) -> bool {
        let given = version.iter().copied().chain(std::iter::repeat(0));
        let ordering = given
            .take(self.numbers.len())
            .cmp(self.numbers.iter().copied());
        match self.op {
            Op::Equal => ordering == Ordering::Equal,
            Op::Greater => ordering == Ordering::Greater,
            Op::GreaterEqual => ordering != Ordering::Less,
            Op::Less => ordering == Ordering::Less,
            Op::LessEqual => ordering != Ordering::Greater,
        }
    }

    fn accepts_major(&self, major: u32) -> bool {
        let wanted = self.numbers[0];
        let only_major = self.numbers.len() == 1;
        match self.op {
            Op::Equal => major == wanted,
            Op::GreaterEqual => major >= wanted,
            Op::LessEqual => major <= wanted,
            Op::Greater => major > wanted || (!only_major && major == wanted),
            Op::Less => major < wanted || (!only_major && major == wanted),
        }
    }
}

impl<V: Version> VersionReq<V> {
    /// Requires exactly `version`: unlike the text `8.5`, not `8.5.1`.
    pub fn exact(version: V) -> Self {
        Self(Kind::Exact(version))
    }

    /// Whether the version that `other` names in full satisfies this requirement.
    /// Always true when `other` does not name one.
    pub fn includes(&self, other: &Self) -> bool {
        match &other.0 {
            Kind::Exact(version) => self.matches(version, &[]),
            _ => true,
        }
    }

    /// Whether `version` satisfies this requirement.
    ///
    /// `lts_majors` lists the long-term support lines, which only the vendor
    /// knows. It is ignored unless the requirement is `lts`.
    pub fn matches(&self, version: &V, lts_majors: &[u32]) -> bool {
        match &self.0 {
            Kind::Exact(wanted) => wanted.names(version),
            _ if version.is_prerelease() => false,
            Kind::Latest => true,
            Kind::Lts => lts_majors.contains(&version.major()),
            Kind::Range(comparators) => comparators.iter().all(|c| c.matches(version.numbers())),
        }
    }

    /// Whether some version of the line `major` could satisfy this requirement.
    /// Used to avoid asking a server about lines that cannot match.
    pub fn accepts_major(&self, major: u32, lts_majors: &[u32]) -> bool {
        match &self.0 {
            Kind::Exact(wanted) => wanted.major() == major,
            Kind::Latest => true,
            Kind::Lts => lts_majors.contains(&major),
            Kind::Range(comparators) => comparators.iter().all(|c| c.accepts_major(major)),
        }
    }

    /// Whether the numbers of `version` satisfy this requirement, even if it is
    /// a pre-release that was not named.
    pub fn matches_ignoring_prerelease(&self, version: &V) -> bool {
        match &self.0 {
            Kind::Exact(wanted) => wanted.names(version),
            Kind::Latest => true,
            Kind::Lts => false,
            Kind::Range(comparators) => comparators.iter().all(|c| c.matches(version.numbers())),
        }
    }

    /// Whether this names one version in full.
    pub fn is_exact(&self) -> bool {
        matches!(&self.0, Kind::Exact(_))
    }

    /// Whether this names a pre-release, such as `28-ea`.
    pub fn is_prerelease(&self) -> bool {
        matches!(&self.0, Kind::Exact(version) if version.is_prerelease())
    }

    /// The newest of `versions` that satisfies this requirement.
    pub fn select<'a>(
        &self,
        versions: impl IntoIterator<Item = &'a V>,
        lts_majors: &[u32],
    ) -> Option<&'a V>
    where
        V: 'a,
    {
        versions
            .into_iter()
            .filter(|version| self.matches(version, lts_majors))
            .max()
    }
}

impl<V: Version> FromStr for VersionReq<V> {
    type Err = ParseError;

    fn from_str(input: &str) -> Result<Self, ParseError> {
        let error = |reason| ParseError::new("version requirement", input, reason);
        let text = input.trim();
        if text.is_empty() {
            return Err(error("it is empty"));
        }
        if text.eq_ignore_ascii_case("latest") {
            return Ok(Self(Kind::Latest));
        }
        if text.eq_ignore_ascii_case("lts") {
            return if V::HAS_LTS {
                Ok(Self(Kind::Lts))
            } else {
                Err(error("`lts` is only available for Java"))
            };
        }
        if text.contains(['<', '>', '=', ',']) {
            return text
                .split(',')
                .map(|part| {
                    let part = part.trim();
                    let (op, numbers) = Op::SYMBOLS
                        .iter()
                        .find_map(|(symbol, op)| Some((*op, part.strip_prefix(symbol)?)))
                        .ok_or_else(|| error("each part needs one of >=, <=, >, < or ="))?;
                    let numbers = parse_numbers(numbers.trim()).map_err(error)?;
                    Ok(Comparator {
                        op,
                        numbers: V::normalize_partial(numbers),
                    })
                })
                .collect::<Result<_, _>>()
                .map(|comparators| Self(Kind::Range(comparators)));
        }
        if text.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
            let numbers = V::normalize_partial(parse_numbers(text).map_err(error)?);
            return Ok(Self(Kind::Range(vec![Comparator {
                op: Op::Equal,
                numbers,
            }])));
        }
        text.parse().map(|version| Self(Kind::Exact(version)))
    }
}

impl<V: Version> fmt::Display for VersionReq<V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let join = |numbers: &[u32]| {
            let parts: Vec<_> = numbers.iter().map(u32::to_string).collect();
            parts.join(".")
        };
        match &self.0 {
            Kind::Latest => f.write_str("latest"),
            Kind::Lts => f.write_str("lts"),
            Kind::Exact(version) => version.fmt(f),
            Kind::Range(comparators) => {
                if let [
                    Comparator {
                        op: Op::Equal,
                        numbers,
                    },
                ] = comparators.as_slice()
                {
                    return f.write_str(&join(numbers));
                }
                for (i, comparator) in comparators.iter().enumerate() {
                    let symbol = Op::SYMBOLS
                        .iter()
                        .find(|(_, op)| *op == comparator.op)
                        .map_or("", |(symbol, _)| symbol);
                    let separator = if i > 0 { "," } else { "" };
                    write!(f, "{separator}{symbol}{}", join(&comparator.numbers))?;
                }
                Ok(())
            }
        }
    }
}
