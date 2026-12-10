# rome

cli companion for [marisko](https://github.com/softmodded/marisko) - custom firmware for the teenage engineering sp-01 stem player.

flashes firmware over the bootloader and manages stems (songs) on the device's storage over usb.

## features

- **firmware flash** — write a `.bin` to the device via the sp-1 bootloader (uart)
- **stem upload** — encode 4 stereo stems (any format, any rate) to 8-channel ima adpcm and upload at ~390 KB/s\n- **album upload** — upload an album folder containing one subfolder per track, each with `drums.wav`, `bass.wav`, `vocals.wav`, and `other.wav`
- **stock TE album fast upload (experimental)** — validate and transfer a prebuilt `.tealbum` image with 96-block CRC32 batches and metadata-last commit; requires Stemware firmware with the matching protocol, not Marisko SP1F v3
- **disk management** — list / add / remove songs, format, read disk info
- **diagnostics** — codec bring-up, ext_csd dump, block read/decode, write probe

## usage

```
# flash firmware
rome flash -p /dev/ttyACM0 build/sp1_firmware.bin

# add a song (4 stems → 8ch ADPCM)
rome song add "my song" drums.flac vocals.flac bass.flac other.flac --bpm 120

# add a song from a folder named after the song
rome song add-folder "My Song" --bpm 120
# My Song/{drums.wav,bass.wav,vocals.wav,other.wav}

# upload album directory (track folders sorted alphabetically)
rome album "Album Folder"
# Album Folder/Track 01/{drums.wav,bass.wav,vocals.wav,other.wav,bpm.txt}
# Album Folder/Track 02/{drums.wav,bass.wav,vocals.wav,other.wav,bpm.txt}
# Each optional bpm.txt contains one integer tempo (20–300); absent means unknown.
# BPM is sent as optional upload metadata for firmware that supports it.

# experimental stock TE image path (requires compatible Stemware firmware)
# One-step pack + fast upload from an album folder (the Windows portable ZIP bundles the packer):
rome te-album-folder -p COM7 "Album Folder" --artist "Artist" --bpm 80
# Track-local artist.txt and bpm.txt override defaults; Rome decodes/resamples supported source stems to 48 kHz PCM16 before packing.
# For an already-built image, the lower-level command remains available:
# Upload the prebuilt image over Stemware's fast USB protocol:
rome te-album -p COM7 album.tealbum

# list / remove / format
rome song list
rome song rm 0
rome format --yes

# device info
rome info
rome codec
```

## permissions

stem management talks raw usb bulk (libusb) to the running firmware so i nee dto bypass the
kernel cdc-acm tty for full throughput. install a udev rule so it works without sudo:

```
echo 'SUBSYSTEM=="usb", ATTRS{idVendor}=="2fe3", ATTRS{idProduct}=="0101", MODE="0666", TAG+="uaccess"' \
  | sudo tee /etc/udev/rules.d/99-sp1.rules
sudo udevadm control --reload-rules && sudo udevadm trigger
```

(firmware flashing uses the bootloaders serial and doesnt need sudo)

## build

```
cargo build --release
```

requires libusb (`pacman -S libusb` / `brew install libusb`).

## license

MIT

## AI stem splitter (Windows portable build)

Rome's AI SPLIT tab uses the bundled Python engine at `engine/` and writes
four stems: drums, bass, vocals, and other. After splitting, Rome analyzes the isolated drums stem and writes a per-track `BPM.txt` when a tempo can be detected. The Windows Actions workflow can
retrieve the engine from the private `Laacklusta/stem-engine` repository.

To enable it:

1. Create a GitHub Release in `Laacklusta/stem-engine` and attach the archive
   as an asset named exactly `engine.zip`.
2. In `Laacklusta/rome`, add an Actions repository secret named
   `STEM_ENGINE_TOKEN`. Its token must have read access to the private
   `stem-engine` repository.
3. Run the **Build Rome for Windows** workflow. The resulting portable ZIP
   includes the engine under `engine/`.

Without the secret or release asset, Rome still builds, but AI splitting is
not included. Keep the token private; never commit it to the repository.
