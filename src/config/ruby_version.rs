//! The supported Ruby version that a declared one is checked as.

use crate::cops::policy::{RubyVersion, SUPPORTED_RUBY_VERSIONS};

/// The supported Ruby version nearest to `text`, or `None` when it is no
/// Ruby version.
pub(crate) fn supported(text: &str) -> Option<RubyVersion> {
    let text = text.trim();
    let mut parts = text.strip_prefix("ruby-").unwrap_or(text).split('.');
    let major: u8 = parts.next()?.parse().ok()?;
    let minor: Option<u8> = parts.next().and_then(|part| part.parse().ok());
    let declared = match (major, minor) {
        (3, Some(5..)) => RubyVersion(4, 0),
        (major, minor) => RubyVersion(major, minor.unwrap_or(u8::MAX)),
    };
    SUPPORTED_RUBY_VERSIONS
        .into_iter()
        .rev()
        .find(|version| *version <= declared)
        .or(Some(SUPPORTED_RUBY_VERSIONS[0]))
}

#[cfg(test)]
mod tests {
    use super::supported;
    use crate::cops::policy::RubyVersion;

    const RUBY_3_4: Option<RubyVersion> = Some(RubyVersion(3, 4));
    const RUBY_4_0: Option<RubyVersion> = Some(RubyVersion(4, 0));

    #[test]
    fn a_declared_version_maps_to_the_nearest_supported_version() {
        for (text, expected) in [
            ("3.4.1", RUBY_3_4),
            ("3.4", RUBY_3_4),
            ("ruby-3.4.7", RUBY_3_4),
            ("3", RUBY_3_4),
            ("3.3.6", RUBY_3_4),
            ("2.7.8", RUBY_3_4),
            ("1.9.3-p551", RUBY_3_4),
            ("4.0.9", RUBY_4_0),
            ("4.0", RUBY_4_0),
            ("ruby-4.0.0", RUBY_4_0),
            ("4", RUBY_4_0),
            ("4.1.0", RUBY_4_0),
            ("5.0.0", RUBY_4_0),
            ("3.5.0-preview1", RUBY_4_0),
            ("3.4.1p0", RUBY_3_4),
            (" 4.0.9 \n", RUBY_4_0),
            ("jruby-9.4.8.0", None),
            ("truffleruby-24.1.0", None),
            ("system", None),
            ("latest", None),
            ("ref:master", None),
            ("", None),
        ] {
            assert_eq!(supported(text), expected, "{text:?}");
        }
    }
}
