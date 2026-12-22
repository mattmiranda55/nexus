use std::io::{Cursor, Read};

use futures_util::StreamExt;
use laravel::time::ToSpan;
use sha2::{Digest, Sha256};

use super::{directory, downloaded};

/// Change the digests below together with this.
pub const VERSION: &str = "1.30.5";

const RELEASES: &str = "https://github.com/axllent/mailpit/releases/download";
const DIGESTS: [(&str, &str); 7] = [
    (
        "mailpit-darwin-amd64.tar.gz",
        "0e49cd351f1a72297ab4879c57895b15686bea534bf66037e8ad2738868617ed",
    ),
    (
        "mailpit-darwin-arm64.tar.gz",
        "8713a5665dc6ba16e08f2b6b70a6ddd490ade23407d18ee59e5a9fceee47f171",
    ),
    (
        "mailpit-linux-386.tar.gz",
        "fa9ad106b86c54aefd9802fd1483d90ec07f82badfabffdedfc551466f094c40",
    ),
    (
        "mailpit-linux-amd64.tar.gz",
        "b1499b23e6207d2728a0f154fd27370d0f608dd8ae1a63b734d089dc7f7a8d6f",
    ),
    (
        "mailpit-linux-arm64.tar.gz",
        "c4c0a587770af1d5fb192e7b580aebfc03115c93da2af308a4b2e227c7d06cd2",
    ),
    (
        "mailpit-windows-amd64.zip",
        "e9663820476f6ac6bb642ac4d7c4e5c514ff42013137447b5163548d49fd8c88",
    ),
    (
        "mailpit-windows-arm64.zip",
        "19d98b1aac56b9e1ce2c4115b97b4823b8cf1267106e9b18fbd5d2c3f739036c",
    ),
];

/// Downloads Mailpit into Nexus's data directory, after checking it's the release we know.
/// `progress` gets the share that has arrived, from 0 to 1.
pub async fn download(progress: impl Fn(f32) + Send + Sync) -> laravel::Result<()> {
    let (asset, digest) = asset(std::env::consts::OS, std::env::consts::ARCH)
        .ok_or_else(|| std::io::Error::other("Mailpit has no release for this system."))?;

    let response = laravel::http::client::get(format!("{RELEASES}/v{VERSION}/{asset}"))
        .timeout(10.minutes())
        .ensure_successful()
        .stream()
        .await?;
    let total: Option<usize> = response
        .header("content-length")
        .and_then(|length| length.parse().ok());
    let mut archive = Vec::with_capacity(total.unwrap_or(0));
    let mut chunks = response.chunks();
    while let Some(chunk) = chunks.next().await {
        archive.extend_from_slice(&chunk?);
        if let Some(total) = total.filter(|total| *total > 0) {
            progress((archive.len() as f32 / total as f32).min(1.0));
        }
    }

    tokio::task::spawn_blocking(move || {
        if hex(&Sha256::digest(&archive)) != digest {
            return Err(std::io::Error::other(
                "The download doesn't match Mailpit's release, so it was thrown away.",
            ));
        }
        Ok(unpack(&archive, asset.ends_with(".zip"))?)
    })
    .await?
    .and_then(|files| {
        std::fs::create_dir_all(directory())?;
        std::fs::write(directory().join("LICENSE"), files.license)?;
        write_program(&files.program)
    })?;

    Ok(())
}

fn asset(os: &str, arch: &str) -> Option<(&'static str, &'static str)> {
    let os = if os == "macos" { "darwin" } else { os };
    let arch = match arch {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        "x86" => "386",
        other => other,
    };
    let start = format!("mailpit-{os}-{arch}.");

    DIGESTS
        .into_iter()
        .find(|(name, _)| name.starts_with(&start))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[derive(Default)]
struct Files {
    program: Vec<u8>,
    license: Vec<u8>,
}

impl Files {
    fn take(&mut self, name: &str, mut contents: impl Read) -> std::io::Result<()> {
        let into = match name {
            "mailpit" | "mailpit.exe" => &mut self.program,
            "LICENSE" => &mut self.license,
            _ => return Ok(()),
        };
        contents.read_to_end(into)?;

        Ok(())
    }
}

fn unpack(archive: &[u8], zip: bool) -> std::io::Result<Files> {
    let mut files = Files::default();
    if zip {
        let mut archive =
            zip::ZipArchive::new(Cursor::new(archive)).map_err(std::io::Error::other)?;
        for index in 0..archive.len() {
            let file = archive.by_index(index).map_err(std::io::Error::other)?;
            let name = file.name().map_err(std::io::Error::other)?.into_owned();
            files.take(&name, file)?;
        }
    } else {
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(archive));
        for file in archive.entries()? {
            let file = file?;
            let name = file
                .path()?
                .to_string_lossy()
                .trim_start_matches("./")
                .to_owned();
            files.take(&name, file)?;
        }
    }
    if files.program.is_empty() {
        return Err(std::io::Error::other(
            "Mailpit's release has no program in it.",
        ));
    }

    Ok(files)
}

/// Written beside the old one and moved over it, so there's never half a program.
fn write_program(program: &[u8]) -> std::io::Result<()> {
    let partial = directory().join("mailpit.partial");
    std::fs::write(&partial, program)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o755))?;
    }

    std::fs::rename(partial, downloaded())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_system_we_build_for_has_a_release() {
        for (os, arch, name) in [
            ("macos", "aarch64", "mailpit-darwin-arm64.tar.gz"),
            ("windows", "x86_64", "mailpit-windows-amd64.zip"),
            ("linux", "x86_64", "mailpit-linux-amd64.tar.gz"),
        ] {
            assert_eq!(asset(os, arch).map(|(name, _)| name), Some(name));
        }
        assert_eq!(asset("freebsd", "x86_64"), None);
    }
}
