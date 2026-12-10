use anyhow::{bail, Result};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

pub const TE_SECTOR_SIZE: usize = 8192;
pub const TE_MAGIC: &[u8; 13] = b"ALBUM_PRESENT";
pub const TE_MAX_ALBUM_SECTORS: u32 = 0x76000;
pub const TE_MAX_SONGS: u8 = 59;
pub const TE_BLOCKS_PER_SECTOR: u32 = 16;
pub const TE_UPLOAD_BATCH_BLOCKS: usize = 96;

pub fn validate_metadata(
    metadata: &[u8; TE_SECTOR_SIZE],
    total_sectors: u32,
    end_magic: &[u8; 13],
) -> Result<()> {
    if &metadata[..13] != TE_MAGIC {
        bail!("album image is missing ALBUM_PRESENT metadata magic");
    }
    if total_sectors < 3 || total_sectors > TE_MAX_ALBUM_SECTORS {
        bail!("album sector count {total_sectors} is outside supported bounds");
    }
    let declared = u32::from_le_bytes(metadata[13..17].try_into().unwrap());
    if declared != total_sectors {
        bail!("metadata declares {declared} sectors but image contains {total_sectors}");
    }
    let songs = metadata[17];
    if songs == 0 || songs > TE_MAX_SONGS {
        bail!("invalid TE album song count {songs}");
    }
    if !metadata[18..82].contains(&0) {
        bail!("album title is not NUL-terminated in metadata");
    }

    let end_sector = total_sectors - 1;
    let mut expected_sector = 1u32;
    for i in 0..songs as usize {
        let off = 82 + i * 136;
        let start = u32::from_le_bytes(metadata[off..off + 4].try_into().unwrap());
        let length = u32::from_le_bytes(metadata[off + 4..off + 8].try_into().unwrap());
        if expected_sector > end_sector || start != expected_sector || length == 0 ||
           length > end_sector - expected_sector {
            bail!("invalid or non-contiguous extent for TE song entry {i}");
        }
        if !metadata[off + 8..off + 72].contains(&0) ||
           !metadata[off + 72..off + 136].contains(&0) {
            bail!("song entry {i} has unterminated artist/title metadata");
        }
        expected_sector += length;
    }
    if expected_sector != end_sector {
        bail!("song extents end at sector {expected_sector}, terminal marker is at {end_sector}");
    }
    if end_magic != TE_MAGIC {
        bail!("album image terminal marker is missing ALBUM_PRESENT");
    }
    Ok(())
}

pub fn validate_image(file: &mut File) -> Result<([u8; TE_SECTOR_SIZE], u32)> {
    let length = file.metadata()?.len();
    if length % TE_SECTOR_SIZE as u64 != 0 {
        bail!("TE album image length is not a whole number of 8192-byte sectors");
    }
    let sectors64 = length / TE_SECTOR_SIZE as u64;
    if sectors64 < 3 || sectors64 > TE_MAX_ALBUM_SECTORS as u64 {
        bail!("TE album image has unsupported sector count {sectors64}");
    }
    let total_sectors = sectors64 as u32;

    let mut metadata = [0u8; TE_SECTOR_SIZE];
    file.seek(SeekFrom::Start(0))?;
    file.read_exact(&mut metadata)?;

    let end_offset = (total_sectors as u64 - 1) * TE_SECTOR_SIZE as u64 +
                     (TE_SECTOR_SIZE - TE_MAGIC.len()) as u64;
    file.seek(SeekFrom::Start(end_offset))?;
    let mut end_magic = [0u8; 13];
    file.read_exact(&mut end_magic)?;
    validate_metadata(&metadata, total_sectors, &end_magic)?;

    file.seek(SeekFrom::Start(TE_SECTOR_SIZE as u64))?;
    Ok((metadata, total_sectors))
}

pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in bytes {
        crc ^= byte as u32;
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320u32 & (0u32.wrapping_sub(crc & 1)));
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> ([u8; TE_SECTOR_SIZE], [u8; 13]) {
        let mut metadata = [b'X'; TE_SECTOR_SIZE];
        metadata[..13].copy_from_slice(TE_MAGIC);
        metadata[13..17].copy_from_slice(&3u32.to_le_bytes());
        metadata[17] = 1;
        metadata[18..24].copy_from_slice(b"Album\0");
        metadata[82..86].copy_from_slice(&1u32.to_le_bytes());
        metadata[86..90].copy_from_slice(&1u32.to_le_bytes());
        metadata[90..97].copy_from_slice(b"Artist\0");
        metadata[154..160].copy_from_slice(b"Track\0");
        (metadata, *TE_MAGIC)
    }

    #[test]
    fn crc32_matches_standard_check_vector() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn validates_stock_te_metadata_and_end_marker() {
        let (metadata, end_magic) = fixture();
        assert!(validate_metadata(&metadata, 3, &end_magic).is_ok());
        let mut broken = metadata;
        broken[82..86].copy_from_slice(&2u32.to_le_bytes());
        assert!(validate_metadata(&broken, 3, &end_magic).is_err());
        assert!(validate_metadata(&fixture().0, 3, b"NOT_ALBUM_END").is_err());
    }
}
