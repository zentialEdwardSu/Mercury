//! All URLs originate here, never from IPC. Bind each download to a single
//! stable GitHub Release, even if a new tag is published between confirmations.
use super::Result;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    time::Duration,
};
use tauri::Url;

const API: &str = "https://api.github.com/repos/zentialEdwardSu/Mercury/releases/latest";
const DOWNLOAD: &str = "https://github.com/zentialEdwardSu/Mercury/releases/download";
const SUMS: &str = "SHA256SUMS.txt";
const MAX_PACKAGE: u64 = 256 * 1024 * 1024;
const MAX_SUMS: u64 = 64 * 1024;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    body: Option<String>,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
    browser_download_url: String,
    state: String,
}

pub(super) struct Offer {
    pub version: String,
    pub notes: String,
    pub size: u64,
    name: String,
    sums_size: u64,
}

fn version(raw: &str) -> Result<[u32; 3]> {
    let mut parts = raw.split('.');
    let mut v = [0; 3];
    for n in &mut v {
        let part = parts.next().ok_or("release")?;
        *n = part.parse().map_err(|_| "release")?;
        if n.to_string() != part {
            return Err("release");
        }
    }
    if parts.next().is_some()
        || v[1] >= 1000
        || v[2] >= 1000
        || !(1..=2_100_000_000)
            .contains(&(u64::from(v[0]) * 1_000_000 + u64::from(v[1]) * 1000 + u64::from(v[2])))
    {
        return Err("release");
    }
    Ok(v)
}

fn package_name(v: &str) -> String {
    if cfg!(windows) {
        format!("Mercury-Windows-x64-{v}.zip")
    } else {
        format!("Mercury-Android-arm64-{v}.apk")
    }
}

impl Release {
    fn asset_size(&self, name: &str, max: u64) -> Result<u64> {
        let mut files = self.assets.iter().filter(|asset| asset.name == name);
        let asset = files.next().ok_or("release")?;
        if files.next().is_some()
            || !(1..=max).contains(&asset.size)
            || asset.state != "uploaded"
            || asset.browser_download_url != format!("{DOWNLOAD}/{}/{name}", self.tag_name)
        {
            return Err("release");
        }
        Ok(asset.size)
    }

    fn offer(self, current: &str) -> Result<Option<Offer>> {
        if self.draft || self.prerelease {
            return Ok(None);
        }
        let v = self.tag_name.strip_prefix('v').ok_or("release")?;
        if version(v)? <= version(current)? {
            return Ok(None);
        }
        let name = package_name(v);
        Ok(Some(Offer {
            size: self.asset_size(&name, MAX_PACKAGE)?,
            sums_size: self.asset_size(SUMS, MAX_SUMS)?,
            name,
            version: v.to_owned(),
            notes: self.body.unwrap_or_default(),
        }))
    }
}

// Permit GitHub's signed asset delivery redirects, never credentials,
// nonstandard ports, cleartext, arbitrary domains or a different repository.
fn redirect(location: &str) -> Result<Url> {
    let url = Url::parse(location).map_err(|_| "release")?;
    if url.scheme() != "https"
        || url.port().is_some()
        || url.password().is_some()
        || !url.username().is_empty()
        || url.fragment().is_some()
        || !matches!(
            url.host_str(),
            Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com")
        )
    {
        return Err("release");
    }
    Ok(url)
}

fn get(url: &str) -> Result<ureq::Response> {
    let metadata = url == API;
    let agent = ureq::AgentBuilder::new()
        .user_agent(concat!("Mercury/", env!("CARGO_PKG_VERSION")))
        .redirects(0)
        .timeout_connect(Duration::from_secs(12))
        .timeout_read(Duration::from_secs(30))
        .timeout(Duration::from_secs(if metadata { 25 } else { 600 }))
        .build();
    let mut target = url.to_owned();
    for _ in 0..4 {
        let response = agent.get(&target).call().map_err(|err| match err {
            ureq::Error::Status(404, _) if metadata => "unpublished",
            ureq::Error::Status(403 | 429, _) => "rate",
            _ => "network",
        })?;
        match response.status() {
            200 => return Ok(response),
            301 | 302 | 303 | 307 | 308 if !metadata => {
                target = redirect(response.header("Location").ok_or("release")?)?.into();
            }
            _ => return Err("release"),
        }
    }
    Err("release")
}

pub(super) fn check() -> Result<Option<Offer>> {
    if !cfg!(any(
        all(windows, target_arch = "x86_64"),
        all(target_os = "android", target_arch = "aarch64")
    )) {
        return Err("unsupported");
    }
    let mut data = Vec::new();
    let response = match get(API) {
        Err("unpublished") => return Ok(None),
        other => other?,
    };
    response
        .into_reader()
        .take(1024 * 1024 + 1)
        .read_to_end(&mut data)
        .map_err(|_| "network")?;
    if data.len() > 1024 * 1024 {
        return Err("release");
    }
    serde_json::from_slice::<Release>(&data)
        .map_err(|_| "release")?
        .offer(env!("CARGO_PKG_VERSION"))
}

fn checksum(text: &str, name: &str) -> Result<[u8; 32]> {
    let mut found = None;
    for line in text.lines() {
        let (hash, file) = line.split_once("  ").ok_or("release")?;
        if file == name {
            if found.is_some() {
                return Err("release");
            }
            let mut digest = [0; 32];
            hex::decode_to_slice(hash, &mut digest).map_err(|_| "release")?;
            found = Some(digest);
        }
    }
    found.ok_or("release")
}

impl Offer {
    pub(super) fn download(
        &self,
        output: &mut impl Write,
        progress: impl FnMut(u64),
    ) -> Result<[u8; 32]> {
        let root = format!("{DOWNLOAD}/v{}", self.version);
        let mut sums = String::new();
        let len = get(&format!("{root}/{SUMS}"))?
            .into_reader()
            .take(self.sums_size + 1)
            .read_to_string(&mut sums)
            .map_err(|_| "network")?;
        if len as u64 != self.sums_size {
            return Err("release");
        }
        let expected = checksum(&sums, &self.name)?;
        let package = get(&format!("{root}/{}", self.name))?;
        copy_verified(
            package.into_reader(),
            output,
            self.size,
            &expected,
            progress,
        )?;
        Ok(expected)
    }
}

pub(super) fn copy_verified(
    mut input: impl Read,
    mut output: impl Write,
    size: u64,
    expected: &[u8; 32],
    mut progress: impl FnMut(u64),
) -> Result<()> {
    let mut buffer = [0; 65536];
    let mut count = 0;
    let mut hash = Sha256::new();
    loop {
        let n = input.read(&mut buffer).map_err(|_| "network")?;
        if n == 0 {
            break;
        }
        count += n as u64;
        if count > size {
            return Err("integrity");
        }
        hash.update(&buffer[..n]);
        output.write_all(&buffer[..n]).map_err(|_| "storage")?;
        progress(count);
    }
    if count != size || &<[u8; 32]>::from(hash.finalize()) != expected {
        return Err("integrity");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Release {
        let assets = [SUMS.to_owned(), package_name("1.10.2")]
            .into_iter()
            .map(|name| Asset {
                browser_download_url: format!("{DOWNLOAD}/v1.10.2/{name}"),
                name,
                state: "uploaded".into(),
                size: 100,
            })
            .collect();
        Release {
            tag_name: "v1.10.2".into(),
            draft: false,
            prerelease: false,
            body: Some("Features".into()),
            assets,
        }
    }

    #[test]
    fn checks_versions_and_release_state() {
        assert_eq!(
            fixture().offer("1.9.90").unwrap().unwrap().version,
            "1.10.2"
        );
        for current in ["1.10.2", "2.0.0"] {
            assert!(fixture().offer(current).unwrap().is_none());
        }
        let mut r = fixture();
        r.prerelease = true;
        assert!(r.offer("1.0.0").unwrap().is_none());
        for tag in [
            "v1.02.3", "1.2.3.", "+1.2.3", "1.02.3", "1.0.0-rc", "1.1000.0", "9999.0.0",
        ] {
            assert!(version(tag).is_err(), "{tag}");
        }
    }

    #[test]
    fn requires_exact_assets_and_safe_redirects() {
        let mut r = fixture();
        r.assets[1].browser_download_url.push_str("?other");
        assert!(r.offer("1.0.0").is_err());
        let mut r = fixture();
        r.assets.push(fixture().assets.remove(0));
        assert!(r.offer("1.0.0").is_err());
        assert!(redirect("https://release-assets.githubusercontent.com/asset?sig=test").is_ok());
        for url in [
            "http://objects.githubusercontent.com/a",
            "https://objects.githubusercontent.com.evil.org/a",
            "https://user@objects.githubusercontent.com/a",
            "https://objects.githubusercontent.com:8443/a",
            "file:///foo",
        ] {
            assert!(redirect(url).is_err());
        }
    }

    #[test]
    fn requires_one_valid_digest_and_exact_payload() {
        let hash: [u8; 32] = Sha256::digest(b"hello").into();
        let row = format!("{}  mercury.zip\n", hex::encode(hash));
        assert_eq!(checksum(&row, "mercury.zip").unwrap(), hash);
        assert!(checksum(&row.repeat(2), "mercury.zip").is_err());
        assert!(checksum(&row, "other.zip").is_err());
        assert!(checksum("bad  mercury.zip", "mercury.zip").is_err());
        for bytes in [b"hell".as_slice(), b"helloo", b"HELLO"] {
            assert_eq!(
                copy_verified(bytes, Vec::new(), 5, &hash, |_| {}),
                Err("integrity")
            );
        }
        let mut out = Vec::new();
        copy_verified(&b"hello"[..], &mut out, 5, &hash, |_| {}).unwrap();
        assert_eq!(out, b"hello");
    }
}
