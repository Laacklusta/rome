use anyhow::{bail, Context, Result};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const STEMS: [&str; 4] = ["drums.wav", "bass.wav", "vocals.wav", "other.wav"];
const MAX_TRACKS: usize = 59;

#[derive(Debug, Clone)]
pub struct TrackInput {
    pub title: String,
    pub artist: String,
    pub bpm: String,
    pub stems: [PathBuf; 4],
}

fn read_override(track: &Path, filename: &str, fallback: &str) -> Result<String> {
    let path = track.join(filename);
    let legacy_path = if filename.eq_ignore_ascii_case("BPM.txt") {
        Some(track.join("bpm.txt"))
    } else {
        None
    };
    let path = if path.is_file() {
        path
    } else if let Some(legacy) = legacy_path.filter(|p| p.is_file()) {
        legacy
    } else {
        return Ok(fallback.to_owned());
    };
    let value = fs::read_to_string(&path)
        .with_context(|| format!("read track metadata {}", path.display()))?
        .trim()
        .to_owned();
    if value.is_empty() {
        bail!("track metadata file {} is empty", path.display());
    }
    Ok(value)
}

pub fn discover_tracks(folder: &Path, default_artist: &str, default_bpm: &str) -> Result<Vec<TrackInput>> {
    if !folder.is_dir() {
        bail!("album path is not a directory: {}", folder.display());
    }
    let mut directories = fs::read_dir(folder)
        .with_context(|| format!("list album folder {}", folder.display()))?
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.path().is_dir())
        .map(|entry| entry.path())
        .collect::<Vec<_>>();
    directories.sort_by_key(|path| {
        path.file_name()
            .map(|name| name.to_string_lossy().to_lowercase())
            .unwrap_or_default()
    });
    if directories.is_empty() {
        bail!("album folder contains no track subfolders");
    }
    if directories.len() > MAX_TRACKS {
        bail!("stock TE album metadata supports at most {MAX_TRACKS} tracks");
    }

    let mut tracks = Vec::with_capacity(directories.len());
    for directory in directories {
        let title = directory
            .file_name()
            .context("track directory has no filename")?
            .to_string_lossy()
            .into_owned();
        let paths = std::array::from_fn(|i| directory.join(STEMS[i]));
        for path in &paths {
            if !path.is_file() {
                let stem_name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string());
                bail!("track folder {} is missing required stem {}", directory.display(), stem_name);
            }
        }
        let artist = read_override(&directory, "artist.txt", default_artist)?;
        let bpm = read_override(&directory, "BPM.txt", default_bpm)?;
        let parsed_bpm = bpm.parse::<f64>()
            .with_context(|| format!("invalid BPM '{}' in track folder {}", bpm, directory.display()))?;
        if !parsed_bpm.is_finite() || parsed_bpm <= 0.0 {
            bail!("BPM must be a finite positive number in track folder {}", directory.display());
        }
        tracks.push(TrackInput { title, artist, bpm, stems: paths });
    }
    Ok(tracks)
}

pub fn build_packer_command(
    packer: &Path,
    output: &Path,
    album_title: &str,
    tracks: &[TrackInput],
) -> Command {
    let mut command = Command::new(packer);
    command.arg("--stems").arg(output).arg(album_title);
    for track in tracks {
        command.arg(&track.title).arg(&track.artist).arg(&track.bpm);
        for stem in &track.stems {
            command.arg(stem);
        }
    }
    command
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root() -> PathBuf {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        std::env::temp_dir().join(format!("rome-te-folder-test-{stamp}"))
    }

    fn make_track(root: &Path, name: &str, bpm: Option<&str>, artist: Option<&str>) {
        let path = root.join(name);
        fs::create_dir_all(&path).unwrap();
        for stem in STEMS {
            fs::write(path.join(stem), b"fixture").unwrap();
        }
        if let Some(value) = bpm {
            fs::write(path.join("bpm.txt"), value).unwrap();
        }
        if let Some(value) = artist {
            fs::write(path.join("artist.txt"), value).unwrap();
        }
    }

    #[test]
    fn discovers_tracks_sorted_and_applies_track_metadata_overrides() {
        let root = temp_root();
        fs::create_dir_all(&root).unwrap();
        make_track(&root, "Track 10", Some("120"), None);
        make_track(&root, "track 02", Some("98"), Some("Local Artist"));
        let tracks = discover_tracks(&root, "Album Artist", "80").unwrap();
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].title, "track 02");
        assert_eq!(tracks[0].artist, "Local Artist");
        assert_eq!(tracks[0].bpm, "98");
        assert_eq!(tracks[1].title, "Track 10");
        assert_eq!(tracks[1].artist, "Album Artist");
        assert_eq!(tracks[1].bpm, "120");
        let command = build_packer_command(Path::new("packer.exe"), Path::new("out.tealbum"), "Album", &tracks);
        let args = command.get_args().map(|arg| arg.to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert_eq!(args[0], "--stems");
        assert_eq!(args[1], "out.tealbum");
        assert_eq!(args[2], "Album");
        assert_eq!(args[3], "track 02");
        assert_eq!(args[4], "Local Artist");
        assert_eq!(args[5], "98");
        assert_eq!(args[6], tracks[0].stems[0].to_string_lossy().into_owned());
        assert_eq!(args[10], "Track 10");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_missing_stem_and_bad_bpm() {
        let root = temp_root();
        fs::create_dir_all(&root).unwrap();
        let broken = root.join("Broken");
        fs::create_dir_all(&broken).unwrap();
        fs::write(broken.join("drums.wav"), b"fixture").unwrap();
        assert!(discover_tracks(&root, "", "80").is_err());
        fs::remove_dir_all(&root).unwrap();

        let root = temp_root();
        fs::create_dir_all(&root).unwrap();
        make_track(&root, "Bad BPM", Some("not-a-number"), None);
        assert!(discover_tracks(&root, "", "80").is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
