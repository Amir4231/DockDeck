use std::fs::{self, File};
use std::io::{Cursor, Read};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};
use flate2::read::GzDecoder;
use tar::Archive;
use zip::ZipArchive;

use crate::services::framework_detect::{
    DetectedFramework, detect_framework, parse_dockerfile_expose, parse_env_example_keys,
};

const MAX_ARCHIVE_FILES: usize = 15_000;
const MAX_EXTRACTED_BYTES: u64 = 250 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct ExtractedArchiveInfo {
    pub file_count: usize,
    pub total_bytes: u64,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct LocalInspection {
    pub framework: DetectedFramework,
    pub has_dockerfile: bool,
    pub has_compose_yml: bool,
    pub detected_port: u16,
    pub env_example_keys: Vec<String>,
    pub package_manager: String,
    pub file_count: usize,
}

/// Safely extracts a `.tar.gz`, `.zip`, or `.tar` archive into `dest_dir`, clearing any prior
/// contents in `dest_dir` and unwrapping a single top-level wrapper folder if present.
pub fn extract_archive_bytes(bytes: &[u8], dest_dir: &Path) -> Result<ExtractedArchiveInfo> {
    if bytes.is_empty() {
        bail!("Archive payload is empty");
    }

    if let Some(parent) = dest_dir.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("Failed to create parent dir {}", parent.display()))?;
    }

    let stage_name = format!(
        ".extract-stage-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    );
    let stage_dir = dest_dir.with_file_name(stage_name);
    if stage_dir.exists() {
        let _ = fs::remove_dir_all(&stage_dir);
    }
    fs::create_dir_all(&stage_dir)
        .with_context(|| format!("Failed to create staging dir {}", stage_dir.display()))?;

    let extract_res = if bytes.len() >= 2 && bytes[0] == 0x1f && bytes[1] == 0x8b {
        let gz = GzDecoder::new(Cursor::new(bytes));
        extract_tar_reader(gz, &stage_dir)
    } else if bytes.len() >= 4
        && (&bytes[..4] == b"PK\x03\x04" || &bytes[..4] == b"PK\x05\x06")
    {
        extract_zip_bytes(bytes, &stage_dir)
    } else {
        extract_tar_reader(Cursor::new(bytes), &stage_dir)
    };

    let info = match extract_res {
        Ok(i) => i,
        Err(e) => {
            let _ = fs::remove_dir_all(&stage_dir);
            return Err(e);
        }
    };

    if info.file_count == 0 {
        let _ = fs::remove_dir_all(&stage_dir);
        bail!("Archive did not contain any extractable files");
    }

    // Check if staging directory has exactly 1 subdirectory and 0 regular files (e.g. GitHub
    // `owner-repo-sha/` tarball wrapper or Finder/Explorer zipped folder) and unwrap it.
    let source_root = detect_single_wrapper_dir(&stage_dir).unwrap_or_else(|| stage_dir.clone());

    if dest_dir.exists() {
        fs::remove_dir_all(dest_dir)
            .with_context(|| format!("Failed to clear target directory {}", dest_dir.display()))?;
    }

    if source_root == stage_dir {
        fs::rename(&stage_dir, dest_dir)
            .with_context(|| format!("Failed to finalize extracted dir {}", dest_dir.display()))?;
    } else {
        fs::rename(&source_root, dest_dir)
            .with_context(|| format!("Failed to unwrap extracted dir {}", dest_dir.display()))?;
        let _ = fs::remove_dir_all(&stage_dir);
    }

    Ok(info)
}

fn detect_single_wrapper_dir(dir: &Path) -> Option<PathBuf> {
    let entries: Vec<_> = fs::read_dir(dir).ok()?.filter_map(|e| e.ok()).collect();
    if entries.len() != 1 {
        return None;
    }
    let only = entries.into_iter().next()?;
    if only.file_type().ok()?.is_dir() {
        Some(only.path())
    } else {
        None
    }
}

fn extract_tar_reader<R: Read>(reader: R, stage_dir: &Path) -> Result<ExtractedArchiveInfo> {
    let mut archive = Archive::new(reader);
    let mut file_count = 0usize;
    let mut total_bytes = 0u64;

    for entry_res in archive.entries().context("Failed to read tar archive")? {
        let mut entry = entry_res.context("Corrupt tar entry")?;
        let entry_type = entry.header().entry_type();

        // Skip pax extended headers / GNU metadata & symlinks/hardlinks for safety
        if entry_type.is_symlink() || entry_type.is_hard_link() {
            bail!("Archive contains unsafe symbolic or hard link entry");
        }
        if !entry_type.is_file() && !entry_type.is_dir() {
            continue;
        }

        let raw_path = entry
            .path()
            .context("Archive entry has invalid UTF-8 path")?
            .into_owned();
        let Some(rel) = sanitize_archive_path(&raw_path)? else {
            continue;
        };
        if rel.as_os_str().is_empty() {
            continue;
        }

        let out_path = stage_dir.join(&rel);
        if entry_type.is_dir() {
            fs::create_dir_all(&out_path)?;
            continue;
        }

        file_count += 1;
        if file_count > MAX_ARCHIVE_FILES {
            bail!(
                "Archive exceeds maximum file count limit ({} files)",
                MAX_ARCHIVE_FILES
            );
        }

        let size = entry.header().size().unwrap_or(0);
        total_bytes = total_bytes.saturating_add(size);
        if total_bytes > MAX_EXTRACTED_BYTES {
            bail!(
                "Archive exceeds maximum extracted size limit ({} MB)",
                MAX_EXTRACTED_BYTES / (1024 * 1024)
            );
        }

        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)?;
        }

        let mut out_file = File::create(&out_path)
            .with_context(|| format!("Failed to create {}", out_path.display()))?;
        std::io::copy(&mut entry, &mut out_file)
            .with_context(|| format!("Failed to extract {}", rel.display()))?;

        #[cfg(unix)]
        if let Ok(mode) = entry.header().mode() {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&out_path, fs::Permissions::from_mode(mode & 0o777));
        }
    }

    Ok(ExtractedArchiveInfo {
        file_count,
        total_bytes,
    })
}

fn extract_zip_bytes(bytes: &[u8], stage_dir: &Path) -> Result<ExtractedArchiveInfo> {
    let mut zip = ZipArchive::new(Cursor::new(bytes)).context("Failed to read zip archive")?;
    let mut file_count = 0usize;
    let mut total_bytes = 0u64;

    for idx in 0..zip.len() {
        let mut entry = zip.by_index(idx).context("Corrupt zip entry")?;
        if entry.is_symlink() {
            bail!("Zip archive contains unsafe symbolic link entry");
        }

        let Some(raw_path) = entry.enclosed_name() else {
            bail!("Zip archive contains unsafe path traversal entry");
        };
        let Some(rel) = sanitize_archive_path(&raw_path)? else {
            continue;
        };
        if rel.as_os_str().is_empty() {
            continue;
        }

        let out_path = stage_dir.join(&rel);
        if entry.is_dir() {
            fs::create_dir_all(&out_path)?;
            continue;
        }

        file_count += 1;
        if file_count > MAX_ARCHIVE_FILES {
            bail!(
                "Archive exceeds maximum file count limit ({} files)",
                MAX_ARCHIVE_FILES
            );
        }

        total_bytes = total_bytes.saturating_add(entry.size());
        if total_bytes > MAX_EXTRACTED_BYTES {
            bail!(
                "Archive exceeds maximum extracted size limit ({} MB)",
                MAX_EXTRACTED_BYTES / (1024 * 1024)
            );
        }

        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent)?;
        }

        let mut out_file = File::create(&out_path)
            .with_context(|| format!("Failed to create {}", out_path.display()))?;
        std::io::copy(&mut entry, &mut out_file)
            .with_context(|| format!("Failed to extract {}", rel.display()))?;

        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&out_path, fs::Permissions::from_mode(mode & 0o777));
        }
    }

    Ok(ExtractedArchiveInfo {
        file_count,
        total_bytes,
    })
}

/// Validates and normalizes an archive relative path, rejecting traversal (`..`) or root prefixes.
/// Returns `Ok(None)` for ignorable OS metadata (`__MACOSX`, `.DS_Store`).
fn sanitize_archive_path(path: &Path) -> Result<Option<PathBuf>> {
    let mut clean = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(part) => {
                let s = part.to_string_lossy();
                if s == "__MACOSX" || s == ".DS_Store" || s == "Thumbs.db" {
                    return Ok(None);
                }
                clean.push(part);
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                bail!("Archive contains unsafe path component: {}", path.display());
            }
        }
    }
    Ok(Some(clean))
}

/// Inspects an extracted local source directory for framework, Dockerfile, port, package manager,
/// and `.env.example` keys.
pub fn inspect_local_dir(dir: &Path) -> Result<LocalInspection> {
    let mut file_names = Vec::new();
    let mut file_count = 0usize;

    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            file_names.push(name);
            file_count += 1;
        }
    }

    let has = |name: &str| file_names.iter().any(|f| f.eq_ignore_ascii_case(name));
    let has_dockerfile = has("Dockerfile");
    let has_compose_yml = has("compose.yml")
        || has("compose.yaml")
        || has("docker-compose.yml")
        || has("docker-compose.yaml");

    let package_json = fs::read_to_string(dir.join("package.json")).ok();
    let dockerfile_text = fs::read_to_string(dir.join("Dockerfile")).ok();
    let env_example = fs::read_to_string(dir.join(".env.example"))
        .ok()
        .or_else(|| fs::read_to_string(dir.join(".env.sample")).ok());

    let framework = detect_framework(&file_names, package_json.as_deref());
    let detected_port = dockerfile_text
        .as_deref()
        .and_then(parse_dockerfile_expose)
        .unwrap_or_else(|| framework.default_port());

    let env_example_keys = env_example
        .as_deref()
        .map(parse_env_example_keys)
        .unwrap_or_default();

    let package_manager = if has("pnpm-lock.yaml") {
        "pnpm".to_string()
    } else if has("yarn.lock") {
        "yarn".to_string()
    } else if has("bun.lockb") || has("bun.lock") {
        "bun".to_string()
    } else {
        "npm".to_string()
    };

    Ok(LocalInspection {
        framework,
        has_dockerfile,
        has_compose_yml,
        detected_port,
        env_example_keys,
        package_manager,
        file_count,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use std::io::Write;
    use tar::Builder;
    use zip::write::SimpleFileOptions;

    fn temp_test_dir(name: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("dockdeck_test_{}_{}", name, nanos))
    }

    #[test]
    fn test_extract_targz_with_wrapper_and_inspect() {
        let mut tar_buf = Vec::new();
        {
            let gz = GzEncoder::new(&mut tar_buf, Compression::default());
            let mut builder = Builder::new(gz);

            let pkg = br#"{"name":"demo","dependencies":{"next":"15.0.0"}}"#;
            let mut header = tar::Header::new_gnu();
            header.set_size(pkg.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(&mut header, "owner-demo-abc1234/package.json", &pkg[..])
                .unwrap();

            let lock = b"lockfileVersion: '9.0'\n";
            let mut lock_hdr = tar::Header::new_gnu();
            lock_hdr.set_size(lock.len() as u64);
            lock_hdr.set_mode(0o644);
            lock_hdr.set_cksum();
            builder
                .append_data(&mut lock_hdr, "owner-demo-abc1234/pnpm-lock.yaml", &lock[..])
                .unwrap();

            builder.into_inner().unwrap().finish().unwrap();
        }

        let dest = temp_test_dir("targz");
        let info = extract_archive_bytes(&tar_buf, &dest).unwrap();
        assert_eq!(info.file_count, 2);
        assert!(dest.join("package.json").exists());

        let insp = inspect_local_dir(&dest).unwrap();
        assert_eq!(insp.framework, DetectedFramework::NextJs);
        assert_eq!(insp.package_manager, "pnpm");
        assert_eq!(insp.detected_port, 3000);

        let _ = fs::remove_dir_all(&dest);
    }

    #[test]
    fn test_extract_zip_archive() {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut buf);
            let opts = SimpleFileOptions::default();
            zw.start_file("my-site/index.html", opts).unwrap();
            zw.write_all(b"<h1>Hello</h1>").unwrap();
            zw.finish().unwrap();
        }

        let dest = temp_test_dir("zip");
        let info = extract_archive_bytes(&buf.into_inner(), &dest).unwrap();
        assert_eq!(info.file_count, 1);
        assert!(dest.join("index.html").exists());

        let insp = inspect_local_dir(&dest).unwrap();
        assert_eq!(insp.framework, DetectedFramework::Static);
        let _ = fs::remove_dir_all(&dest);
    }

    #[test]
    fn test_rejects_path_traversal() {
        assert!(sanitize_archive_path(Path::new("../etc/passwd")).is_err());
        assert!(sanitize_archive_path(Path::new("/etc/passwd")).is_err());
        assert!(sanitize_archive_path(Path::new("src/../../secret")).is_err());
        assert_eq!(
            sanitize_archive_path(Path::new("__MACOSX/._foo")).unwrap(),
            None
        );
    }
}
