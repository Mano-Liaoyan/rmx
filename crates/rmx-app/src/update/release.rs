//! A GitHub release, as `GET /repos/{owner}/{repo}/releases/latest` describes it.

use serde_json::Value;

use super::version::Version;

/// What the updater needs of a release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    pub version: Version,
    /// The release's page, opened when there is nothing here to install.
    pub page: String,
    pub assets: Vec<Asset>,
    /// The file that installs over this copy of rmx, once the check has looked. None when there
    /// is none, or it could not be put in place, and the release page is all there is.
    pub file: Option<Asset>,
}

/// A file attached to a release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asset {
    /// A plain file name: one with a path in it is not taken.
    pub name: String,
    pub url: String,
    /// In bytes, which the download has to come to.
    pub size: u64,
}

impl Release {
    /// Read the API's answer. `schemes` are the URL schemes links may use: `https://` only,
    /// unless the feed was pointed elsewhere for testing.
    pub fn parse(json: &str, schemes: &[&str]) -> Result<Self, String> {
        let value: Value = serde_json::from_str(json)
            .map_err(|err| format!("The release feed is not JSON: {err}"))?;
        let text =
            |value: &Value, key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
        let linked = |url: &str| schemes.iter().any(|scheme| url.starts_with(scheme));

        let tag = text(&value, "tag_name").ok_or("The release feed names no tag")?;
        let version = Version::parse(&tag)
            .ok_or_else(|| format!("The latest release, {tag}, is not a version"))?;
        let page = text(&value, "html_url").filter(|url| linked(url)).unwrap_or_default();
        let assets = value
            .get("assets")
            .and_then(Value::as_array)
            .map(|assets| {
                assets
                    .iter()
                    .filter_map(|asset| {
                        let name = text(asset, "name")?;
                        let url = text(asset, "browser_download_url")?;
                        let size = asset.get("size")?.as_u64()?;
                        let plain = !name.is_empty()
                            && !name.contains(['/', '\\', ':'])
                            && name != "."
                            && name != "..";
                        (plain && linked(&url)).then_some(Asset { name, url, size })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(Self { tag, version, page, assets, file: None })
    }

    /// The version without its `v`, as the interface shows it.
    pub fn label(&self) -> &str {
        self.tag.strip_prefix(['v', 'V']).unwrap_or(&self.tag)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HTTPS: &[&str] = &["https://"];

    /// The shape of the real answer, trimmed to what is read.
    const LATEST: &str = r#"{
        "html_url": "https://github.com/Mano-Liaoyan/rmx/releases/tag/v0.1.17",
        "tag_name": "v0.1.17",
        "name": "rmx 0.1.17",
        "draft": false,
        "prerelease": false,
        "assets": [
            {
                "name": "rmx-0.1.17-x64.msi",
                "size": 7942144,
                "browser_download_url": "https://github.com/Mano-Liaoyan/rmx/releases/download/v0.1.17/rmx-0.1.17-x64.msi"
            },
            {
                "name": "SHA256SUMS",
                "size": 355,
                "browser_download_url": "https://github.com/Mano-Liaoyan/rmx/releases/download/v0.1.17/SHA256SUMS"
            }
        ]
    }"#;

    #[test]
    fn the_latest_release_is_read_with_its_files() {
        let release = Release::parse(LATEST, HTTPS).unwrap();
        assert_eq!(release.tag, "v0.1.17");
        assert_eq!(release.label(), "0.1.17");
        assert_eq!(release.version, Version::parse("0.1.17").unwrap());
        assert_eq!(release.page, "https://github.com/Mano-Liaoyan/rmx/releases/tag/v0.1.17");
        assert_eq!(release.assets.len(), 2);
        assert_eq!(release.assets[0].name, "rmx-0.1.17-x64.msi");
        assert_eq!(release.assets[0].size, 7_942_144);
        assert_eq!(release.file, None, "the check decides that");
    }

    #[test]
    fn a_release_without_a_version_tag_or_json_is_an_error() {
        assert!(Release::parse("<html>rate limited</html>", HTTPS).is_err());
        assert!(Release::parse(r#"{"assets": []}"#, HTTPS).is_err());
        let err = Release::parse(r#"{"tag_name": "nightly"}"#, HTTPS).unwrap_err();
        assert!(err.contains("nightly"), "{err}");
    }

    #[test]
    fn files_with_paths_or_other_schemes_are_left_out() {
        let json = r#"{
            "tag_name": "v1.0.0",
            "html_url": "http://example.com/page",
            "assets": [
                {"name": "../rmx.exe", "size": 1, "browser_download_url": "https://h/a"},
                {"name": "C:rmx.exe", "size": 1, "browser_download_url": "https://h/b"},
                {"name": "rmx.exe", "size": 1, "browser_download_url": "http://h/c"},
                {"name": "rmx.exe", "size": 1, "browser_download_url": "file:///tmp/rmx.exe"},
                {"name": "rmx.exe", "browser_download_url": "https://h/no-size"},
                {"name": "rmx.exe", "size": 5, "browser_download_url": "https://h/ok"}
            ]
        }"#;
        let release = Release::parse(json, HTTPS).unwrap();
        assert_eq!(release.page, "", "an http page is not opened");
        assert_eq!(release.assets.len(), 1);
        assert_eq!(release.assets[0].url, "https://h/ok");

        let local = Release::parse(json, &["https://", "file://"]).unwrap();
        assert_eq!(local.assets.len(), 2, "a test feed may point at local files");
    }
}
