//! Asks GitHub for the latest published release.

use std::time::Duration;

use serde::Deserialize;

use super::app_info::{RELEASES_URL, REPOSITORY, VERSION};

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    pub url: String,
}

#[derive(Deserialize)]
struct Answer {
    tag_name: String,
    html_url: String,
}

/// The latest release if newer than this build, otherwise None (also when GitHub cannot be reached). Blocks.
pub fn find_newer_release() -> Option<Release> {
    let mut config = ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(15)));
    if cfg!(any(windows, target_os = "macos")) {
        // The system's own TLS, with its certificates.
        let provider = ureq::tls::TlsProvider::NativeTls;
        config = config.tls_config(
            ureq::tls::TlsConfig::builder().provider(provider).root_certs(ureq::tls::RootCerts::PlatformVerifier).build(),
        );
    }
    let agent: ureq::Agent = config.build().into();
    let mut response = agent
        .get(format!("https://api.github.com/repos/{REPOSITORY}/releases/latest"))
        .header("User-Agent", format!("Overboard/{VERSION}"))
        .header("Accept", "application/vnd.github+json")
        .call()
        .ok()?;
    let answer: Answer = serde_json::from_reader(response.body_mut().as_reader()).ok()?;
    newer(answer, VERSION)
}

fn newer(answer: Answer, current: &str) -> Option<Release> {
    let version = answer.tag_name.trim_start_matches('v');
    // The address is opened as is: it has to be a page of the project.
    let url = if answer.html_url.starts_with(RELEASES_URL) { answer.html_url.clone() } else { RELEASES_URL.into() };
    is_newer(version, current).then(|| Release { version: version.into(), url })
}

/// Compares x.y.z versions; anything else (pre-releases, development builds) never counts as newer.
fn is_newer(candidate: &str, current: &str) -> bool {
    let parse = |v: &str| v.split('.').map(|n| n.parse::<u32>().ok()).collect::<Option<Vec<_>>>().filter(|v| v.len() >= 2);
    matches!((parse(candidate), parse(current)), (Some(a), Some(b)) if a > b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions() {
        assert!(is_newer("0.10.0", "0.9.1"));
        assert!(!is_newer("0.2.0", "0.2.0"));
        assert!(!is_newer("0.1.9", "0.2.0"));
        assert!(!is_newer("1.0.0-beta", "0.2.0"));
        assert!(!is_newer("1.0.0", "0.0.0-dev"));
        assert!(!is_newer("", "0.2.0"));
    }

    #[test]
    fn only_opens_pages_of_the_project() {
        let answer = |url: &str| Answer { tag_name: "v9.0.0".into(), html_url: url.into() };
        let page = "https://github.com/Pfauwadel/overboard/releases/tag/v9.0.0";
        assert_eq!(newer(answer(page), "0.2.0"), Some(Release { version: "9.0.0".into(), url: page.into() }));
        assert_eq!(newer(answer("file:///c:/x.exe"), "0.2.0").unwrap().url, RELEASES_URL);
    }
}
