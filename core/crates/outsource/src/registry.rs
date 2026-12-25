//! The compressed size of a `docker://` image, asked of its registry, so a bid can price the pull.

use serde_json::Value;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

const MANIFESTS: &str = "application/vnd.oci.image.index.v1+json, application/vnd.docker.distribution.manifest.list.v2+json, application/vnd.oci.image.manifest.v1+json, application/vnd.docker.distribution.manifest.v2+json";

/// `None` when the registry does not say within five seconds. Each container is asked about once.
pub async fn image_bytes(container: &str) -> Option<u64> {
    static KNOWN: Mutex<Option<HashMap<String, Option<u64>>>> = Mutex::new(None);
    if let Some(known) = KNOWN.lock().unwrap().get_or_insert_default().get(container) {
        return *known;
    }
    let bytes = tokio::time::timeout(Duration::from_secs(5), ask(container)).await.ok().flatten();
    KNOWN.lock().unwrap().get_or_insert_default().insert(container.into(), bytes);
    bytes
}

async fn ask(container: &str) -> Option<u64> {
    let (base, reference) = locate(container)?;
    let http = reqwest::Client::new();
    let mut token = None;
    let mut manifest = get(&http, &format!("{base}/manifests/{reference}"), &mut token).await?;
    if let Some(all) = manifest["manifests"].as_array() {
        let amd64 = all.iter().find(|m| m["platform"]["architecture"] == "amd64" && m["platform"]["os"] == "linux")?;
        manifest = get(&http, &format!("{base}/manifests/{}", amd64["digest"].as_str()?), &mut token).await?;
    }
    manifest["layers"].as_array()?.iter().map(|l| l["size"].as_u64()).sum()
}

/// The repository's API address and the tag or digest a `docker://` address names.
fn locate(container: &str) -> Option<(String, String)> {
    let image = container.strip_prefix("docker://")?;
    let (host, path) = match image.split_once('/') {
        Some((h, rest)) if h.contains(['.', ':']) || h == "localhost" => (h, rest),
        _ => ("docker.io", image),
    };
    let (repo, reference) = match path.split_once('@') {
        Some((repo, digest)) => (repo.split(':').next()?, digest),
        None => path.rsplit_once(':').unwrap_or((path, "latest")),
    };
    let (host, repo) = match host {
        "docker.io" if !repo.contains('/') => ("registry-1.docker.io", format!("library/{repo}")),
        "docker.io" => ("registry-1.docker.io", repo.into()),
        _ => (host, repo.into()),
    };
    Some((format!("https://{host}/v2/{repo}"), reference.into()))
}

/// Gets a manifest, first fetching the anonymous token a registry asks for.
async fn get(http: &reqwest::Client, url: &str, token: &mut Option<String>) -> Option<Value> {
    let send = |token: Option<String>| {
        let req = http.get(url).header("Accept", MANIFESTS);
        token.into_iter().fold(req, |req, t| req.bearer_auth(t)).send()
    };
    let mut resp = send(token.clone()).await.ok()?;
    if resp.status() == 401 && token.is_none() {
        let ask = resp.headers().get("www-authenticate")?.to_str().ok()?.strip_prefix("Bearer ")?.to_string();
        let field = |k: &str| ask.split(&format!("{k}=\"")).nth(1)?.split('"').next().map(String::from);
        let query: Vec<(&str, String)> = ["service", "scope"].into_iter().filter_map(|k| Some((k, field(k)?))).collect();
        let grant: Value = http.get(field("realm")?).query(&query).send().await.ok()?.json().await.ok()?;
        *token = grant["token"].as_str().or(grant["access_token"].as_str()).map(String::from);
        resp = send(token.clone()).await.ok()?;
    }
    resp.error_for_status().ok()?.json().await.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_names_its_registry_repository_and_reference() {
        for (container, base, reference) in [
            ("docker://python:3.12-slim", "https://registry-1.docker.io/v2/library/python", "3.12-slim"),
            ("docker://staphb/samtools", "https://registry-1.docker.io/v2/staphb/samtools", "latest"),
            ("docker://quay.io/a/b/c:1", "https://quay.io/v2/a/b/c", "1"),
            ("docker://host:5000/x@sha256:ab", "https://host:5000/v2/x", "sha256:ab"),
        ] {
            assert_eq!(locate(container), Some((base.to_string(), reference.to_string())), "{container}");
        }
        assert_eq!(locate("oras://x/y:1"), None);
    }

    /// Asks the real registries: `cargo test -p outsource -- --ignored registries`.
    #[tokio::test]
    #[ignore]
    async fn registries_tell_the_size() {
        for c in ["docker://python:3.12-slim", "docker://quay.io/biocontainers/samtools:1.21--h50ea8bc_0", "docker://ghcr.io/astral-sh/uv:0.5.0"] {
            println!("{c} {:?}", image_bytes(c).await);
            assert!(image_bytes(c).await.is_some_and(|b| b > 10_000_000), "{c}");
        }
        assert_eq!(image_bytes("docker://python:no-such-tag").await, None);
    }
}
