mod adpcm;
mod disk;
mod flash;
mod proto;
mod te_album;
mod te_album_folder;
mod gui;

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use indicatif::{ProgressBar, ProgressStyle};

// ── CLI ───────────────────────────────────────────────────────────────────────

#[derive(Parser)]
#[command(name = "rome", about = "SP-1 toolkit — firmware flasher and song manager")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Flash firmware .bin to the device via the bootloader
    Flash {
        #[arg(short, long)]
        port: Option<String>,
        firmware: Option<PathBuf>,
        #[arg(short, long)]
        list: bool,
        #[arg(short, long)]
        verbose: bool,
    },

    /// Show device info (disk header + song list)
    Info {
        #[arg(short, long)]
        port: Option<String>,
    },

    /// Format the eMMC disk (clears all songs)
    Format {
        #[arg(short, long)]
        port: Option<String>,
        #[arg(long)]
        yes: bool,
    },

    /// Pack and upload an album folder containing one subfolder per track with four stereo stems
    TeAlbumFolder {
        /// Serial port (auto-detected if omitted)
        #[arg(short, long)]
        port: Option<String>,
        /// Album folder with track subfolders
        folder: PathBuf,
        /// Metadata album title (defaults to folder name)
        #[arg(long)]
        album_title: Option<String>,
        /// Default artist; track-local artist.txt overrides
        #[arg(long, default_value = "")]
        artist: String,
        /// Default BPM; track-local bpm.txt overrides
        #[arg(long, default_value = "80")]
        bpm: String,
        /// Path to te_album_pack_stems executable (defaults beside Rome.exe)
        #[arg(long)]
        packer: Option<PathBuf>,
    },

    /// Upload a prebuilt stock-TE .tealbum image using Stemware's fast batched protocol
    TeAlbum {
        /// Serial port (auto-detected if omitted)
        #[arg(short, long)]
        port: Option<String>,
        /// Raw stock-TE album image created by te_album_pack
        image: PathBuf,
    },

    /// Upload an album folder containing one subfolder per track
    Album {
        /// Serial port (auto-detected if omitted)
        #[arg(short, long)]
        port: Option<String>,
        /// Album directory; each child track folder must contain drums.wav, bass.wav, vocals.wav, other.wav
        folder: PathBuf,
    },

    /// Song management
    Song {
        #[command(subcommand)]
        cmd: SongCmd,
    },

}

#[derive(Subcommand)]
enum SongCmd {
    /// Upload a song (4 stereo WAV stems → 8-channel IMA-ADPCM)
    Add {
        /// Serial port (auto-detected if omitted)
        #[arg(short, long)]
        port: Option<String>,

        /// Song name (max 23 chars)
        name: String,
        /// Track tempo in BPM (20–300); stored on-device for beat-synced looping
        #[arg(long, value_parser = clap::value_parser!(u16).range(20..=300))]
        bpm: Option<u16>,

        /// Stem 1 WAV (e.g. drums) — 48 kHz, 16-bit, stereo
        stem1: PathBuf,

        /// Stem 2 WAV (e.g. bass)
        stem2: PathBuf,

        /// Stem 3 WAV (e.g. vocals)
        stem3: PathBuf,

        /// Stem 4 WAV (e.g. other)
        stem4: PathBuf,
    },

    /// Upload a song from a folder containing drums.wav, bass.wav, vocals.wav, and other.wav
    AddFolder {
        #[arg(short, long)]
        port: Option<String>,
        /// Folder containing the four stem files; folder name is used as the song title
        folder: PathBuf,
        /// Track tempo in BPM (20–300); stored on-device for beat-synced looping
        #[arg(long, value_parser = clap::value_parser!(u16).range(20..=300))]
        bpm: Option<u16>,
    },

    /// Remove a song from the library by catalog index
    Rm {
        #[arg(short, long)]
        port: Option<String>,
        /// Catalog index shown by `rome info`
        idx: u16,
    },

    /// List all songs on the device
    List {
        #[arg(short, long)]
        port: Option<String>,
    },
}

// ── Audio loading ─────────────────────────────────────────────────────────────

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

/// Linear interpolation resample from src_rate to 48000 Hz.
fn resample_to_48k(samples: &[i16], src_rate: u32) -> Vec<i16> {
    const DST_RATE: u32 = 48000;
    if src_rate == DST_RATE { return samples.to_vec(); }
    let ratio = DST_RATE as f64 / src_rate as f64;
    let dst_len = (samples.len() as f64 * ratio).ceil() as usize;
    let mut out = Vec::with_capacity(dst_len);
    for i in 0..dst_len {
        let src_pos = i as f64 / ratio;
        let idx = src_pos as usize;
        let frac = src_pos - idx as f64;
        let s0 = samples.get(idx).copied().unwrap_or(0) as f64;
        let s1 = samples.get(idx + 1).copied().unwrap_or(0) as f64;
        let v = (s0 + frac * (s1 - s0)).round() as i32;
        out.push(v.clamp(-32768, 32767) as i16);
    }
    out
}

/// Load any audio file (WAV, FLAC, MP3, OGG…) and return (left, right) at 48 kHz.
/// Mono files are duplicated to stereo. Multi-channel files use ch 0 + ch 1.
fn load_audio_stereo(path: &PathBuf) -> Result<(Vec<i16>, Vec<i16>)> {
    let file = std::fs::File::open(path)
        .with_context(|| format!("cannot open {}", path.display()))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());

    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }

    let probed = symphonia::default::get_probe()
        .format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default())
        .with_context(|| format!("cannot probe {}", path.display()))?;

    let mut format = probed.format;
    let track = format.default_track()
        .ok_or_else(|| anyhow::anyhow!("{}: no audio track", path.display()))?;

    let sample_rate = track.codec_params.sample_rate
        .ok_or_else(|| anyhow::anyhow!("{}: unknown sample rate", path.display()))?;
    let n_channels = track.codec_params.channels
        .map(|c| c.count())
        .unwrap_or(2);
    let track_id = track.id;

    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .with_context(|| format!("{}: unsupported codec", path.display()))?;

    let mut left_raw: Vec<i16> = Vec::new();
    let mut right_raw: Vec<i16> = Vec::new();

    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(SymphoniaError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(SymphoniaError::ResetRequired) => continue,
            Err(e) => return Err(e).context("decode error"),
        };
        if packet.track_id() != track_id { continue; }

        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(SymphoniaError::IoError(_)) => break,
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(e) => return Err(e).context("decode error"),
        };

        let spec = *decoded.spec();
        let mut buf: SampleBuffer<i16> = SampleBuffer::new(decoded.capacity() as u64, spec);
        buf.copy_interleaved_ref(decoded);
        let samples = buf.samples();

        let ch = n_channels.max(1);
        for frame in samples.chunks(ch) {
            left_raw.push(frame[0]);
            right_raw.push(if ch >= 2 { frame[1] } else { frame[0] });
        }
    }

    if left_raw.is_empty() {
        bail!("{}: decoded no samples", path.display());
    }

    if sample_rate != 48000 {
        eprintln!("    resampling {} Hz → 48000 Hz", sample_rate);
    }
    let left  = resample_to_48k(&left_raw, sample_rate);
    let right = resample_to_48k(&right_raw, sample_rate);
    Ok((left, right))
}

// ── Device helpers ────────────────────────────────────────────────────────────

fn open_dev(port: Option<&str>) -> Result<proto::DeviceConn> {
    match port {
        Some(p) => proto::DeviceConn::open(p),
        None    => proto::DeviceConn::open_auto(),
    }
}

fn progress_bar(total_blocks: u64) -> ProgressBar {
    let pb = ProgressBar::new(total_blocks * 512);
    pb.set_style(
        ProgressStyle::with_template(
            "  [{bar:40.cyan/blue}] {pos_block}/{len_block} blocks  {binary_bytes_per_sec}  eta {eta}"
        )
        .unwrap()
        .with_key("pos_block", |s: &indicatif::ProgressState, w: &mut dyn std::fmt::Write| {
            write!(w, "{}", s.pos() / 512).unwrap()
        })
        .with_key("len_block", |s: &indicatif::ProgressState, w: &mut dyn std::fmt::Write| {
            write!(w, "{}", s.len().unwrap_or(0) / 512).unwrap()
        })
        .progress_chars("=>-"),
    );
    pb
}

// ── Commands ──────────────────────────────────────────────────────────────────

fn cmd_info(port: Option<&str>) -> Result<()> {
    let mut dev = open_dev(port)?;
    dev.ping().context("ping failed")?;

    let raw = dev.disk_info()?;
    let hdr = disk::DiskHeader::from_block(&raw);

    if !hdr.is_valid() {
        println!("Disk: NOT FORMATTED");
        println!("  raw[0..16]: {:02X?}", &raw[0..16]);
        println!("  magic: 0x{:08X} (want 0x{:08X})", hdr.magic, disk::DISK_MAGIC);
        println!("  version: {} (want {})", hdr.version, disk::DISK_VERSION);
        println!("Run `rome format` to initialize.");
        return Ok(());
    }

    println!("Disk: v{}  songs: {}  next free block: {}",
        hdr.version, hdr.song_count, hdr.next_free_block);

    if hdr.song_count == 0 {
        println!("Songs: (none)");
        return Ok(());
    }

    let catalog = dev.catalog_read()?;
    let songs = disk::parse_catalog(&catalog);

    println!("Songs:");
    for (i, song) in songs.iter().enumerate().take(hdr.song_count as usize) {
        if song.is_free() {
            println!("  [{i:3}] (deleted)");
        } else {
            let secs = song.block_count as f64 * adpcm::SAMPLES_PER_BLOCK as f64 / 48000.0;
            println!("  [{i:3}] \"{}\"  {} blocks  ({:.0}m{:.0}s)",
                song.name_str(), song.block_count,
                (secs / 60.0).floor(), secs % 60.0);
        }
    }
    Ok(())
}

fn cmd_format(port: Option<&str>, confirmed: bool) -> Result<()> {
    if !confirmed {
        eprint!("This will erase all songs. Type 'yes' to confirm: ");
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        if line.trim() != "yes" {
            bail!("aborted");
        }
    }
    let mut dev = open_dev(port)?;
    dev.ping().context("ping failed")?;
    dev.disk_format()?;
    eprintln!("rome: disk formatted");
    Ok(())
}

fn cmd_song_add(
    port: Option<&str>,
    name: &str,
    stems: [&PathBuf; 4],
    bpm: Option<u16>,
) -> Result<()> {
    if let Some(value) = bpm {
        if !(20..=300).contains(&value) {
            bail!("BPM must be between 20 and 300");
        }
    }
    if name.len() > 23 {
        bail!("song name too long (max 23 chars)");
    }

    eprintln!("rome: loading stems...");
    let mut channel_pcm: [Vec<i16>; adpcm::CHANNELS] = std::array::from_fn(|_| Vec::new());

    for (stem_idx, path) in stems.iter().enumerate() {
        let (left, right) = load_audio_stereo(path)?;
        let n = left.len();
        // Pad all channels to same length
        let target = channel_pcm[0].len().max(n);
        for ch in channel_pcm.iter_mut() {
            ch.resize(target, 0);
        }
        let ch_l = stem_idx * 2;
        let ch_r = stem_idx * 2 + 1;
        channel_pcm[ch_l] = left;
        channel_pcm[ch_l].resize(target, 0);
        channel_pcm[ch_r] = right;
        channel_pcm[ch_r].resize(target, 0);
        eprintln!("  stem {}: {} ({} frames)", stem_idx + 1, path.display(), n);
    }

    // Pad all channels to the same length
    let max_len = channel_pcm.iter().map(|c| c.len()).max().unwrap_or(0);
    for ch in channel_pcm.iter_mut() {
        ch.resize(max_len, 0);
    }

    eprintln!("rome: encoding {} frames → 8ch IMA-ADPCM...", max_len);
    let blocks = adpcm::encode_8ch(&channel_pcm);
    let secs = max_len as f64 / 48000.0;
    eprintln!("rome: {} blocks, {:.0}m{:.0}s, {:.1} MB",
        blocks.len(), (secs / 60.0).floor(), secs % 60.0,
        blocks.len() as f64 * 512.0 / 1_048_576.0);

    // Bake decimated per-stem VU levels (4 bytes/decim), appended after audio.
    let levels = adpcm::bake_stem_levels(&blocks);
    let level_blocks = adpcm::pack_levels(&levels);
    eprintln!("rome: baked {} per-stem VU bytes → {} level blocks", levels.len(), level_blocks.len());
    let mut stream: Vec<[u8; 512]> = Vec::with_capacity(blocks.len() + level_blocks.len());
    stream.extend_from_slice(&blocks);
    stream.extend_from_slice(&level_blocks);

    let mut dev = open_dev(port)?;
    dev.ping().context("ping failed")?;

    let mut name_bytes = [0u8; 24];
    let nb = name.as_bytes();
    name_bytes[..nb.len().min(23)].copy_from_slice(&nb[..nb.len().min(23)]);

    eprintln!("rome: uploading \"{}\" ({} blocks, BPM {})...",
        name, blocks.len(), bpm.map(|v| v.to_string()).unwrap_or_else(|| "unknown".into()));
    let song_idx = dev.song_begin(&name_bytes, blocks.len() as u32, level_blocks.len() as u32, bpm)?;

    const BATCH: usize = 96;
    let pb = progress_bar(stream.len() as u64);
    let mut sent = 0usize;
    for chunk in stream.chunks(BATCH) {
        if let Err(e) = dev.song_multiblock(chunk) {
            pb.finish_and_clear();
            eprintln!("rome: FAILED after {} blocks ok; failing batch = blocks [{}..{}]",
                      sent, sent, sent + chunk.len());
            return Err(e);
        }
        sent += chunk.len();
        pb.inc(chunk.len() as u64 * 512);
    }
    pb.finish_and_clear();

    dev.song_commit()?;
    eprintln!("rome: upload complete — catalog index {song_idx}");
    Ok(())
}

fn cmd_te_album_upload(port: Option<&str>, image: &PathBuf) -> Result<()> {
    let mut dev = open_dev(port)?;
    dev.te_album_capabilities()
        .context("device does not advertise Stemware stock-TE fast album protocol")?;
    cmd_te_album_upload_connected(&mut dev, image)
}

fn cmd_te_album_upload_connected(dev: &mut proto::DeviceConn, image: &PathBuf) -> Result<()> {
    use std::fs::File;
    use std::io::Read;

    let mut file = File::open(image)
        .with_context(|| format!("cannot open stock TE album image {}", image.display()))?;
    let (metadata, total_sectors) = te_album::validate_image(&mut file)
        .with_context(|| format!("validate stock TE album image {}", image.display()))?;
    let total_blocks = (total_sectors as u64 - 1u64) * te_album::TE_BLOCKS_PER_SECTOR as u64;
    eprintln!(
        "rome: validated stock TE image — {} tracks, {} sectors, {:.2} MiB",
        metadata[17],
        total_sectors,
        total_sectors as f64 * te_album::TE_SECTOR_SIZE as f64 / (1024.0 * 1024.0)
    );

    dev.te_album_begin(total_sectors)?;

    const BLOCK_SIZE: usize = 512;
    let pb = progress_bar(total_blocks);
    let mut sent_blocks = 0u64;
    while sent_blocks < total_blocks {
        let count = (total_blocks - sent_blocks)
            .min(te_album::TE_UPLOAD_BATCH_BLOCKS as u64) as usize;
        let byte_count = count * BLOCK_SIZE;
        let mut data = vec![0u8; byte_count];
        if let Err(e) = file.read_exact(&mut data) {
            pb.finish_and_clear();
            let _ = dev.te_album_abort();
            return Err(e).with_context(|| format!("read album image at block {sent_blocks}"));
        }

        let crc = te_album::crc32(&data);
        if let Err(e) = dev.te_album_batch(count as u16, crc, &data) {
            pb.finish_and_clear();
            if dev.te_album_abort().is_err() {
                eprintln!("rome: abort command could not be acknowledged; reconnect before retrying");
            }
            eprintln!(
                "rome: FAILED after {sent_blocks} blocks; rejected batch begins at block {sent_blocks}"
            );
            return Err(e).context("stock TE album batch acknowledgement failed");
        }

        sent_blocks += count as u64;
        pb.inc(byte_count as u64);
    }
    pb.finish_and_clear();

    if let Err(e) = dev.te_album_commit(&metadata) {
        let _ = dev.te_album_abort();
        return Err(e).context("stock TE album metadata-last commit failed");
    }
    eprintln!(
        "rome: stock TE album transfer complete — {} tracks, {} data blocks",
        metadata[17], total_blocks
    );
    Ok(())
}

fn write_pcm16_stereo_wav(path: &PathBuf, left: &[i16], right: &[i16]) -> Result<()> {
    use std::io::Write;

    let frames = left.len().max(right.len());
    if frames == 0 {
        bail!("cannot write empty stereo WAV {}", path.display());
    }
    let data_size = (frames as u64) * 4u64;
    if data_size > (u32::MAX - 36) as u64 {
        bail!("normalized stem is too large for RIFF/WAVE: {}", path.display());
    }
    let data_size = data_size as u32;
    let mut writer = std::io::BufWriter::new(
        std::fs::File::create(path).with_context(|| format!("create normalized WAV {}", path.display()))?
    );
    writer.write_all(b"RIFF")?;
    writer.write_all(&(36u32 + data_size).to_le_bytes())?;
    writer.write_all(b"WAVEfmt ")?;
    writer.write_all(&16u32.to_le_bytes())?;
    writer.write_all(&1u16.to_le_bytes())?;
    writer.write_all(&2u16.to_le_bytes())?;
    writer.write_all(&48_000u32.to_le_bytes())?;
    writer.write_all(&192_000u32.to_le_bytes())?;
    writer.write_all(&4u16.to_le_bytes())?;
    writer.write_all(&16u16.to_le_bytes())?;
    writer.write_all(b"data")?;
    writer.write_all(&data_size.to_le_bytes())?;
    for frame in 0..frames {
        writer.write_all(&left.get(frame).copied().unwrap_or(0).to_le_bytes())?;
        writer.write_all(&right.get(frame).copied().unwrap_or(0).to_le_bytes())?;
    }
    writer.flush()?;
    Ok(())
}

fn cmd_te_album_folder(
    port: Option<&str>,
    folder: &PathBuf,
    album_title: Option<&str>,
    artist: &str,
    bpm: &str,
    packer_override: Option<&Path>,
) -> Result<()> {
    use std::time::{SystemTime, UNIX_EPOCH};

    const STEM_NAMES: [&str; 4] = ["drums.wav", "bass.wav", "vocals.wav", "other.wav"];
    let tracks = te_album_folder::discover_tracks(folder, artist, bpm)?;
    let title = album_title.map(str::to_owned).unwrap_or_else(|| {
        folder.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "Album".to_owned())
    });

    let packer = if let Some(path) = packer_override {
        path.to_path_buf()
    } else {
        let executable = std::env::current_exe().context("locate Rome executable")?;
        let directory = executable.parent().context("Rome executable has no parent directory")?;
        directory.join(if cfg!(windows) { "te_album_pack_stems.exe" } else { "te_album_pack_stems" })
    };
    if !packer.is_file() {
        bail!("stock TE folder packer not found at {}; build/package te_album_pack_stems or pass --packer", packer.display());
    }

    /* Negotiate before decoding/encoding: Marisko/SP1F firmware must reject this
     * capability request before any album data or storage-mode operation. */
    let mut dev = open_dev(port)?;
    dev.te_album_capabilities()
        .context("device does not advertise Stemware stock-TE fast album protocol")?;

    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)
        .unwrap_or_default().as_nanos();
    let temp_root = std::env::temp_dir().join(format!("rome-stock-te-{stamp}"));
    let source_dir = temp_root.join("normalized-stems");
    let image = temp_root.join("album.tealbum");
    std::fs::create_dir_all(&source_dir)
        .with_context(|| format!("create temporary album workspace {}", source_dir.display()))?;

    /* Decode each source stem through Rome's existing Symphonia loader and
     * resample to 48 kHz. Only one stereo stem's PCM vectors are resident at a
     * time; the C packer then reads normalized files frame-by-frame. */
    let normalized_result: Result<Vec<te_album_folder::TrackInput>> = (|| {
        let mut normalized_tracks = Vec::with_capacity(tracks.len());
        for (index, track) in tracks.iter().enumerate() {
            let track_dir = source_dir.join(format!("track-{index:02}"));
            std::fs::create_dir_all(&track_dir)?;
            let stems = std::array::from_fn(|stem| track_dir.join(STEM_NAMES[stem]));
            for stem in 0..4 {
                let (left, right) = load_audio_stereo(&track.stems[stem])
                    .with_context(|| format!("decode/resample {}", track.stems[stem].display()))?;
                write_pcm16_stereo_wav(&stems[stem], &left, &right)?;
            }
            let mut normalized = track.clone();
            normalized.stems = stems;
            normalized_tracks.push(normalized);
        }
        Ok(normalized_tracks)
    })();
    let normalized_tracks = match normalized_result {
        Ok(tracks) => tracks,
        Err(error) => {
            let _ = std::fs::remove_dir_all(&temp_root);
            return Err(error).context("normalize album stems to 48 kHz PCM16");
        }
    };

    let mut command = te_album_folder::build_packer_command(&packer, &image, &title, &normalized_tracks);
    let output = match command.output() {
        Ok(output) => output,
        Err(error) => {
            let _ = std::fs::remove_dir_all(&temp_root);
            return Err(error).with_context(|| format!("run stock TE packer {}", packer.display()));
        }
    };
    if !output.stdout.is_empty() {
        eprint!("{}", String::from_utf8_lossy(&output.stdout));
    }
    if !output.stderr.is_empty() {
        eprint!("{}", String::from_utf8_lossy(&output.stderr));
    }
    let _ = std::fs::remove_dir_all(&source_dir);
    if !output.status.success() {
        let _ = std::fs::remove_file(&image);
        let _ = std::fs::remove_dir_all(&temp_root);
        bail!("stock TE album packer failed with status {}", output.status);
    }

    let transfer = cmd_te_album_upload_connected(&mut dev, &image);
    if transfer.is_ok() {
        if let Err(cleanup) = std::fs::remove_file(&image) {
            eprintln!("rome: warning: could not remove temporary album image {}: {cleanup}", image.display());
        }
        let _ = std::fs::remove_dir_all(&temp_root);
    } else {
        eprintln!("rome: retaining packed album image for retry: {}", image.display());
    }
    transfer
}

fn read_optional_bpm_file(folder: &Path) -> Result<Option<u16>> {
    // Prefer the documented uppercase filename; accept the earlier lowercase
    // spelling too so existing libraries remain uploadable on every platform.
    let upper = folder.join("BPM.txt");
    let lower = folder.join("bpm.txt");
    let path = if upper.is_file() { upper } else { lower };
    if !path.is_file() {
        return Ok(None);
    }
    let raw = std::fs::read_to_string(&path)
        .with_context(|| format!("cannot read {}", path.display()))?;
    let parsed = raw.trim().parse::<f64>();
    let value = match parsed {
        Ok(value) if value.is_finite() && (20.0..=300.0).contains(&value) => value.round() as u16,
        _ => {
            eprintln!("rome: warning: ignoring invalid BPM in {} (expected 20–300); song will upload without BPM", path.display());
            return Ok(None);
        }
    };
    Ok(Some(value))
}

fn cmd_album_upload(port: Option<&str>, folder: &PathBuf) -> Result<()> {
    if !folder.is_dir() {
        bail!("album path is not a directory: {}", folder.display());
    }

    let mut tracks: Vec<PathBuf> = std::fs::read_dir(folder)
        .with_context(|| format!("cannot read album folder {}", folder.display()))?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.is_dir())
        .collect();

    tracks.sort_by(|a, b| {
        a.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_lowercase()
            .cmp(&b.file_name().and_then(|n| n.to_str()).unwrap_or("").to_lowercase())
    });

    if tracks.is_empty() {
        bail!("album folder contains no track subfolders");
    }

    eprintln!("rome: uploading {} tracks from {}", tracks.len(), folder.display());
    for (i, track_folder) in tracks.iter().enumerate() {
        let name = track_folder.file_name()
            .and_then(|n| n.to_str())
            .context("track folder name is not valid UTF-8")?;
        if name.len() > 23 {
            bail!("track name '{}' is too long (max 23 UTF-8 bytes)", name);
        }

        let drums = track_folder.join("drums.wav");
        let bass = track_folder.join("bass.wav");
        let vocals = track_folder.join("vocals.wav");
        let other = track_folder.join("other.wav");
        for stem in [&drums, &bass, &vocals, &other] {
            if !stem.is_file() {
                bail!("track '{}' is missing required file {}", name, stem.display());
            }
        }

        let bpm = read_optional_bpm_file(track_folder)?;
        eprintln!("rome: track {}/{} — {} (BPM {})", i + 1, tracks.len(), name,
            bpm.map(|v| v.to_string()).unwrap_or_else(|| "unknown".into()));
        cmd_song_add(port, name, [&drums, &bass, &vocals, &other], bpm)?;
    }

    eprintln!("rome: album upload complete");
    Ok(())
}

fn cmd_song_add_folder(port: Option<&str>, folder: &PathBuf, bpm_override: Option<u16>) -> Result<()> {
    if !folder.is_dir() {
        bail!("song folder is not a directory: {}", folder.display());
    }

    let name = folder.file_name()
        .and_then(|n| n.to_str())
        .context("folder name is not valid UTF-8")?;
    if name.len() > 23 {
        bail!("song folder name '{}' is too long (max 23 UTF-8 bytes)", name);
    }

    let drums = folder.join("drums.wav");
    let bass = folder.join("bass.wav");
    let vocals = folder.join("vocals.wav");
    let other = folder.join("other.wav");
    for stem in [&drums, &bass, &vocals, &other] {
        if !stem.is_file() {
            bail!("song folder is missing required file {}", stem.display());
        }
    }

    let bpm = match bpm_override { Some(value) => Some(value), None => read_optional_bpm_file(folder)? };
    eprintln!("rome: song {} (BPM {})", name, bpm.map(|v| v.to_string()).unwrap_or_else(|| "unknown".into()));
    cmd_song_add(port, name, [&drums, &bass, &vocals, &other], bpm)
}

fn cmd_song_rm(port: Option<&str>, idx: u16) -> Result<()> {
    let mut dev = open_dev(port)?;
    dev.ping().context("ping failed")?;
    dev.song_remove(idx)?;
    eprintln!("rome: removed song {idx}");
    Ok(())
}

fn cmd_song_list(port: Option<&str>) -> Result<()> {
    cmd_info(port)
}

// ── Entry point ───────────────────────────────────────────────────────────────

fn main() -> Result<()> {
    if std::env::args_os().len() == 1 {
        gui::run().map_err(|e| anyhow::anyhow!("GUI error: {e}"))?;
        return Ok(());
    }
    let cli = Cli::parse();

    match cli.cmd {
        Cmd::Flash { port, firmware, list, verbose } => {
            flash::run(port.as_deref(), firmware.as_deref(), list, verbose)
        }
        Cmd::Info   { port }       => cmd_info(port.as_deref()),
        Cmd::Format { port, yes }  => cmd_format(port.as_deref(), yes),
        Cmd::TeAlbum { port, image } => cmd_te_album_upload(port.as_deref(), &image),
        Cmd::TeAlbumFolder { port, folder, album_title, artist, bpm, packer } => cmd_te_album_folder(port.as_deref(), &folder, album_title.as_deref(), &artist, &bpm, packer.as_deref()),
        Cmd::Album { port, folder } => cmd_album_upload(port.as_deref(), &folder),
        Cmd::Song   { cmd }        => match cmd {
            SongCmd::Add { port, name, stem1, stem2, stem3, stem4, bpm } => {
                cmd_song_add(port.as_deref(), &name, [&stem1, &stem2, &stem3, &stem4], bpm)
            }
            SongCmd::AddFolder { port, folder, bpm } => {
                cmd_song_add_folder(port.as_deref(), &folder, bpm)
            }
            SongCmd::Rm   { port, idx } => cmd_song_rm(port.as_deref(), idx),
            SongCmd::List { port }      => cmd_song_list(port.as_deref()),
        },
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn reads_decimal_bpm_txt_and_ignores_invalid_values() {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let folder = std::env::temp_dir().join(format!("rome-bpm-test-{stamp}"));
        std::fs::create_dir_all(&folder).unwrap();

        std::fs::write(folder.join("BPM.txt"), "127.6\\n").unwrap();
        assert_eq!(read_optional_bpm_file(&folder).unwrap(), Some(128));

        std::fs::write(folder.join("BPM.txt"), "tempo unknown\\n").unwrap();
        assert_eq!(read_optional_bpm_file(&folder).unwrap(), None);

        std::fs::remove_file(folder.join("BPM.txt")).unwrap();
        assert_eq!(read_optional_bpm_file(&folder).unwrap(), None);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn writes_canonical_48khz_pcm16_stereo_wave_and_pads_short_channel() {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("rome-normalized-wav-{stamp}.wav"));
        write_pcm16_stereo_wav(&path, &[1, -2], &[3]).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()), 44);
        assert_eq!(&bytes[8..12], b"WAVE");
        assert_eq!(u32::from_le_bytes(bytes[24..28].try_into().unwrap()), 48_000);
        assert_eq!(u32::from_le_bytes(bytes[28..32].try_into().unwrap()), 192_000);
        assert_eq!(u32::from_le_bytes(bytes[40..44].try_into().unwrap()), 8);
        assert_eq!(&bytes[44..48], &[1, 0, 3, 0]);
        assert_eq!(&bytes[48..52], &[254, 255, 0, 0]);
        std::fs::remove_file(path).unwrap();
    }
}
