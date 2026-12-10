//! Release tags compared as semantic versions: `v1.2.3`, `1.2.3-rc.1`, `v1.2.3+build`.

use std::cmp::Ordering;

/// A version as SemVer 2.0 orders it. Build metadata is dropped, since it plays no part in the
/// order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    /// The dot-separated identifiers after `-`, empty for a release.
    pre: Vec<Identifier>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Identifier {
    Number(u64),
    Text(String),
}

impl Version {
    /// Read a tag, with or without its leading `v`. None for anything that is not a version.
    pub fn parse(tag: &str) -> Option<Self> {
        let text = tag.trim();
        let text = text.strip_prefix(['v', 'V']).unwrap_or(text);
        let text = text.split_once('+').map_or(text, |(version, _build)| version);
        let (core, pre) = match text.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (text, None),
        };
        let mut numbers = core.split('.').map(number);
        let (major, minor, patch) = (numbers.next()??, numbers.next()??, numbers.next()??);
        if numbers.next().is_some() {
            return None;
        }
        let pre = match pre {
            None => Vec::new(),
            Some(pre) => pre.split('.').map(identifier).collect::<Option<_>>()?,
        };
        Some(Self { major, minor, patch, pre })
    }
}

/// A number with no leading zero, as SemVer asks.
fn number(text: &str) -> Option<u64> {
    let digits = !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    if !digits || (text.len() > 1 && text.starts_with('0')) {
        return None;
    }
    text.parse().ok()
}

fn identifier(text: &str) -> Option<Identifier> {
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-') {
        return None;
    }
    if text.bytes().all(|byte| byte.is_ascii_digit()) {
        return number(text).map(Identifier::Number);
    }
    Some(Identifier::Text(text.to_owned()))
}

impl Ord for Identifier {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Number(a), Self::Number(b)) => a.cmp(b),
            (Self::Text(a), Self::Text(b)) => a.cmp(b),
            // Numeric identifiers sort before alphanumeric ones.
            (Self::Number(_), Self::Text(_)) => Ordering::Less,
            (Self::Text(_), Self::Number(_)) => Ordering::Greater,
        }
    }
}

impl PartialOrd for Identifier {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                // A pre-release comes before the release it leads to.
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                // Field by field, and a longer list wins when one is a prefix of the other.
                (false, false) => self.pre.cmp(&other.pre),
            })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(tag: &str) -> Version {
        Version::parse(tag).unwrap_or_else(|| panic!("{tag} is a version"))
    }

    #[test]
    fn tags_read_with_or_without_their_v() {
        assert_eq!(v("v0.1.17"), v("0.1.17"));
        assert_eq!((v("v1.20.3").major, v("v1.20.3").minor, v("v1.20.3").patch), (1, 20, 3));
        assert_eq!(v("v1.2.3+linux.5"), v("1.2.3"), "build metadata takes no part");
    }

    #[test]
    fn what_is_not_a_version_is_refused() {
        for tag in
            ["", "v", "1.2", "1.2.3.4", "1.02.3", "v1.2.x", "1.2.3-", "1.2.3-rc..1", "1.2.3-rc_1"]
        {
            assert_eq!(Version::parse(tag), None, "{tag:?}");
        }
    }

    #[test]
    fn numbers_compare_as_numbers_not_text() {
        assert!(v("v0.1.10") > v("v0.1.9"));
        assert!(v("v0.2.0") > v("v0.1.99"));
        assert!(v("v1.0.0") > v("v0.99.99"));
        assert_eq!(v("v0.1.17").cmp(&v("0.1.17")), Ordering::Equal);
    }

    #[test]
    fn pre_releases_come_before_their_release_in_semver_order() {
        // The example in SemVer 2.0, section 11.
        let order = [
            "1.0.0-alpha",
            "1.0.0-alpha.1",
            "1.0.0-alpha.beta",
            "1.0.0-beta",
            "1.0.0-beta.2",
            "1.0.0-beta.11",
            "1.0.0-rc.1",
            "1.0.0",
        ];
        for pair in order.windows(2) {
            assert!(v(pair[0]) < v(pair[1]), "{} < {}", pair[0], pair[1]);
        }
        assert!(v("v0.2.0-rc1") > v("v0.1.17"));
    }
}
