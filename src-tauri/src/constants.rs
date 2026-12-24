//! Built-in official registry constants for zero-config startup.
//!
//! All values can be overridden at compile time via environment variables
//! (e.g. `HZ_OFFICIAL_GITHUB_REPO`, `HZ_OFFICIAL_NPM_REGISTRY_PKG`).

pub const OFFICIAL_GITHUB_REPO: &str = match option_env!("HZ_OFFICIAL_GITHUB_REPO") {
    Some(val) => val,
    None => "NyaNyaMan/hangar-zero-modules",
};

pub const OFFICIAL_GITHUB_BRANCH: &str = match option_env!("HZ_OFFICIAL_GITHUB_BRANCH") {
    Some(val) => val,
    None => "main",
};

pub const OFFICIAL_NPM_REGISTRY_PKG: &str = match option_env!("HZ_OFFICIAL_NPM_REGISTRY_PKG") {
    Some(val) => val,
    None => "@nyanyaman/hz-registry",
};

pub const REGISTRY_SOURCE_TIMEOUT_SECS: u64 = 4;

/// Built-in fallback GitHub Release accelerator prefixes used when the remote
/// `registry.json` does not supply `github_mirror_prefixes` or all listed ones fail.
pub const DEFAULT_GITHUB_MIRROR_PREFIXES: &[&str] = &[
    "https://ghfast.top/",
    "https://gh-proxy.com/",
    "https://hk.gh-proxy.com/",
    "https://ghproxy.net/",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfficialSourceKind {
    /// Fetches npm `.../latest` metadata, reads `dist.tarball`, downloads `.tgz`
    /// into memory and extracts `package/registry.json` without touching disk.
    NpmTarball,
    /// Fetches `registry.json` directly over HTTP(S).
    DirectJson,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfficialRegistrySource {
    pub id: String,
    pub name: String,
    pub kind: OfficialSourceKind,
    pub url: String,
}

pub fn official_registry_sources(github_mirror_prefix: Option<&str>) -> Vec<OfficialRegistrySource> {
    let raw_github_url = format!(
        "https://raw.githubusercontent.com/{OFFICIAL_GITHUB_REPO}/{OFFICIAL_GITHUB_BRANCH}/registry/registry.json"
    );

    let mut sources = vec![
        OfficialRegistrySource {
            id: "npmmirror".to_string(),
            name: "npmmirror".to_string(),
            kind: OfficialSourceKind::NpmTarball,
            url: format!("https://registry.npmmirror.com/{OFFICIAL_NPM_REGISTRY_PKG}/latest"),
        },
        OfficialRegistrySource {
            id: "jsdelivr".to_string(),
            name: "jsDelivr".to_string(),
            kind: OfficialSourceKind::DirectJson,
            url: format!(
                "https://cdn.jsdelivr.net/gh/{OFFICIAL_GITHUB_REPO}@{OFFICIAL_GITHUB_BRANCH}/registry/registry.json"
            ),
        },
        OfficialRegistrySource {
            id: "npmjs".to_string(),
            name: "npmjs".to_string(),
            kind: OfficialSourceKind::NpmTarball,
            url: format!("https://registry.npmjs.org/{OFFICIAL_NPM_REGISTRY_PKG}/latest"),
        },
    ];

    if let Some(prefix) = github_mirror_prefix.map(str::trim).filter(|s| !s.is_empty()) {
        let normalized = if prefix.ends_with('/') {
            prefix.to_string()
        } else {
            format!("{prefix}/")
        };
        sources.push(OfficialRegistrySource {
            id: "github_mirror".to_string(),
            name: "GitHub 加速".to_string(),
            kind: OfficialSourceKind::DirectJson,
            url: format!("{normalized}{raw_github_url}"),
        });
    }

    sources.push(OfficialRegistrySource {
        id: "github_raw".to_string(),
        name: "GitHub Raw".to_string(),
        kind: OfficialSourceKind::DirectJson,
        url: raw_github_url,
    });

    sources
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn official_sources_prioritize_npmmirror_then_cdn_then_github() {
        let sources = official_registry_sources(None);
        let ids: Vec<_> = sources.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, vec!["npmmirror", "jsdelivr", "npmjs", "github_raw"]);
        assert_eq!(sources[0].kind, OfficialSourceKind::NpmTarball);
        assert!(sources[0].url.contains("registry.npmmirror.com"));
        assert!(sources[1].url.contains("cdn.jsdelivr.net/gh/"));

        let with_prefix = official_registry_sources(Some("https://ghfast.top"));
        let ids_pref: Vec<_> = with_prefix.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(
            ids_pref,
            vec!["npmmirror", "jsdelivr", "npmjs", "github_mirror", "github_raw"]
        );
        assert!(with_prefix[3].url.starts_with("https://ghfast.top/https://raw.githubusercontent.com/"));
    }
}
