//! The UI can confirm only a version discovered at the official KPM source.
//! A source entry never supplies a command, a redirect base, or a local path.
use serde::Deserialize;
use std::io;

pub const RELEASES: &str = "https://github.com/zentialEdwardSu/Mercury/releases";
pub const NOTES_LIMIT: usize = 12 * 1024;

#[derive(Deserialize)]
struct Index {
    manifest_version: u32,
    id: String,
    packages: Packages,
}

#[derive(Deserialize)]
struct Packages {
    mercury: Package,
}

#[derive(Deserialize)]
struct Package {
    artifacts: [Artifact; 1],
}

#[derive(Deserialize)]
struct Artifact {
    version: [u32; 3],
    supported_platforms: [String; 1],
    dependencies: [String; 0],
    url: String,
    sha256: String,
}

#[derive(Debug, PartialEq)]
pub struct Release {
    pub version: String,
    pub sha256: String,
}

pub fn index(bytes: &[u8], current: [u32; 3]) -> io::Result<Option<Release>> {
    let source: Index = serde_json::from_slice(bytes)?;
    let [artifact] = source.packages.mercury.artifacts;
    let [major, minor, patch] = artifact.version;
    let version = format!("{major}.{minor}.{patch}");
    if source.manifest_version != 2
        || source.id != "mercury"
        || artifact.supported_platforms != ["kindlehf"]
        || !artifact.dependencies.is_empty()
        || major > 2100
        || minor >= 1000
        || patch >= 1000
        || artifact.url != format!("{RELEASES}/download/v{version}/mercury_{version}_kindlehf.kpkg")
        || artifact.sha256.len() != 64
        || !artifact
            .sha256
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok((artifact.version > current).then_some(Release {
        version,
        sha256: artifact.sha256,
    }))
}

impl Release {
    pub fn notes(&self, bytes: &[u8]) -> io::Result<String> {
        let body = std::str::from_utf8(bytes).map_err(|_| io::ErrorKind::InvalidData)?;
        let heading = format!("## Mercury v{}\n", self.version);
        if !body.starts_with(&heading)
            || !body.contains("\n- ")
            || body
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut notes = String::new();
        for line in body[heading.len()..]
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
        {
            // Use plain text. Omit Markdown link destinations on the reader.
            let mut rest = line.trim_start_matches('#').trim_start();
            while let Some((prefix, link)) = rest.split_once('[')
                && let Some((title, url)) = link.split_once("](https://")
                && let Some((_, suffix)) = url.split_once(')')
            {
                notes.push_str(prefix);
                notes.push_str(title);
                rest = suffix;
            }
            notes.push_str(rest);
            notes.push('\n');
            if notes.len() > NOTES_LIMIT {
                notes.truncate(notes.floor_char_boundary(NOTES_LIMIT - 4));
                notes.push_str("\n…");
                break;
            }
        }
        notes.retain(|c| !matches!(c,'\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'));
        Ok(notes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn accepts_only_the_declared_newer_kindle_release() {
        let target = json!({
            "manifest_version": 2, "id":"mercury",
            "packages":{"mercury":{"artifacts":[{
                "version":[1,10,1],"supported_platforms":["kindlehf"],"dependencies":[],
                "url":format!("{RELEASES}/download/v1.10.1/mercury_1.10.1_kindlehf.kpkg"),
                "sha256":"b".repeat(64)
            }]}}
        });
        let bytes = serde_json::to_vec(&target).unwrap();
        let release = index(&bytes, [1, 9, 14]).unwrap().unwrap();
        assert_eq!(release.version, "1.10.1");
        assert_eq!(index(&bytes, [1, 10, 1]).unwrap(), None);
        assert_eq!(index(&bytes, [2, 0, 0]).unwrap(), None);
        for (key, bad) in [
            ("version", json!([1, 2, 3])),
            ("url", json!("https://other/mercury.kpkg")),
            ("supported_platforms", json!(["kindlepw2"])),
            ("dependencies", json!(["other"])),
            ("sha256", json!("invalid")),
        ] {
            let mut changed = target.clone();
            changed["packages"]["mercury"]["artifacts"][0][key] = bad;
            assert!(index(&serde_json::to_vec(&changed).unwrap(), [1, 1, 1]).is_err());
        }
        assert!(release.notes(b"## Mercury v1.10.2\n- New\n").is_err());
        let notes = release
            .notes(b"## Mercury v1.10.1\n### Fixes\n- [Fix](https://github.com/test)\n")
            .unwrap();
        assert_eq!(notes, "Fixes\n- Fix\n");
        assert_eq!(
            release
                .notes("## Mercury v1.10.1\n- \u{202e}Fix\u{2069}\n".as_bytes())
                .unwrap(),
            "- Fix\n"
        );
        let large = format!("## Mercury v1.10.1\n- {}", "✓".repeat(5000));
        assert!(release.notes(large.as_bytes()).unwrap().len() <= NOTES_LIMIT);
    }
}
