use anyhow::{anyhow, bail, Context, Result};
use serialport::SerialPortType;
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::time::Duration;
use rusb::{Direction, TransferType, UsbContext};

pub const CMD_PING: u8         = 0x01;
pub const CMD_DISK_INFO: u8    = 0x02;
pub const CMD_DISK_FORMAT: u8  = 0x03;
pub const CMD_SONG_BEGIN: u8      = 0x04;
pub const CMD_SONG_BLOCK: u8      = 0x05;
pub const CMD_SONG_COMMIT: u8     = 0x06;
pub const CMD_SONG_REMOVE: u8     = 0x07;
pub const CMD_CATALOG_READ: u8    = 0x08;
pub const CMD_SONG_MULTIBLOCK: u8 = 0x09;
pub const CMD_TE_ALBUM_CAPABILITIES: u8 = 0x1F;
pub const CMD_TE_ALBUM_BEGIN: u8 = 0x20;
pub const CMD_TE_ALBUM_BATCH: u8 = 0x21;
pub const CMD_TE_ALBUM_COMMIT: u8 = 0x22;
pub const CMD_TE_ALBUM_ABORT: u8 = 0x23;

const STATUS_OK: u8  = 0x00;
const STATUS_ERR: u8 = 0xFF;

pub const DEVICE_VID: u16 = 0x2FE3;
pub const DEVICE_PID: u16 = 0x0101;

pub fn find_device_port() -> Option<String> {
    serialport::available_ports().ok()?.into_iter().find_map(|info| {
        if let SerialPortType::UsbPort(usb) = info.port_type {
            if usb.vid == DEVICE_VID && usb.pid == DEVICE_PID {
                return Some(info.port_name);
            }
        }
        None
    })
}

pub fn list_ports() -> Result<()> {
    let ports = serialport::available_ports().context("cannot list serial ports")?;
    if ports.is_empty() {
        println!("No serial ports found.");
        return Ok(());
    }
    for info in &ports {
        let tag = match &info.port_type {
            SerialPortType::UsbPort(usb) if usb.vid == DEVICE_VID && usb.pid == DEVICE_PID => {
                " ← SP-1 Stem Player"
            }
            _ => "",
        };
        println!("{}{}", info.port_name, tag);
    }
    Ok(())
}

enum Transport {
    Usb {
        handle: rusb::DeviceHandle<rusb::Context>,
        ep_in: u8,
        ep_out: u8,
    },
    Serial(Box<dyn serialport::SerialPort>),
}

pub struct DeviceConn {
    transport: Transport,
    timeout: Duration,
    rbuf: VecDeque<u8>,
}

impl DeviceConn {
    /// On Windows, use the built-in CDC serial driver rather than trying to
    /// open the composite USB device through libusb. On other platforms retain
    /// the raw bulk-transfer backend.
    pub fn open(port_name: &str) -> Result<Self> {
        #[cfg(windows)]
        {
            return Self::open_serial(port_name);
        }
        #[cfg(not(windows))]
        {
            let _ = port_name;
            Self::open_auto()
        }
    }

    #[cfg(windows)]
    fn open_serial(port_name: &str) -> Result<Self> {
        let mut port = serialport::new(port_name, 115_200)
            .timeout(Duration::from_secs(10))
            .open()
            .with_context(|| format!("open SP-1 serial port {port_name}"))?;

        // Marisko uses CDC DTR as its host-connected signal. Explicitly assert
        // it before sending commands so the firmware sees an active host.
        port.write_data_terminal_ready(true)
            .context("assert CDC DTR")?;
        Ok(Self {
            transport: Transport::Serial(port),
            timeout: Duration::from_secs(10),
            rbuf: VecDeque::new(),
        })
    }

    pub fn open_auto() -> Result<Self> {
        #[cfg(windows)]
        {
            let port = find_device_port()
                .ok_or_else(|| anyhow!("SP-1 serial port not found; specify --port COM7"))?;
            return Self::open_serial(&port);
        }
        #[cfg(not(windows))]
        {
        let ctx = rusb::Context::new().context("init libusb")?;
        for dev in ctx.devices().context("list usb devices")?.iter() {
            let desc = match dev.device_descriptor() { Ok(d) => d, Err(_) => continue };
            if desc.vendor_id() != DEVICE_VID || desc.product_id() != DEVICE_PID { continue; }

            // Find the CDC-Data interface (class 0x0A) and its bulk IN/OUT endpoints.
            let cfg = dev.active_config_descriptor().context("read config descriptor")?;
            let mut found: Option<(u8, u8, u8)> = None;
            for iface in cfg.interfaces() {
                for id in iface.descriptors() {
                    if id.class_code() != 0x0A { continue; }
                    let (mut ep_in, mut ep_out) = (0u8, 0u8);
                    for ep in id.endpoint_descriptors() {
                        if ep.transfer_type() != TransferType::Bulk { continue; }
                        match ep.direction() {
                            Direction::In  => ep_in = ep.address(),
                            Direction::Out => ep_out = ep.address(),
                        }
                    }
                    if ep_in != 0 && ep_out != 0 {
                        found = Some((iface.number(), ep_in, ep_out));
                    }
                }
            }
            let (iface, ep_in, ep_out) =
                found.ok_or_else(|| anyhow!("SP-1 has no CDC-data bulk interface"))?;

            let mut handle = dev.open().context(
                "open SP-1 USB device (permission denied? add a udev rule for \
                 2fe3:0101 or run with sudo)")?;
            handle.set_auto_detach_kernel_driver(true).ok();
            handle.claim_interface(iface).context("claim CDC-data interface")?;
            return Ok(Self {
                transport: Transport::Usb { handle, ep_in, ep_out },
                timeout: Duration::from_secs(10),
                rbuf: VecDeque::new(),
            });
        }
        bail!("SP-1 not found (USB {DEVICE_VID:04x}:{DEVICE_PID:04x}). Is the firmware running?");
        }
    }

    fn write_all(&mut self, data: &[u8]) -> Result<()> {
        match &mut self.transport {
            Transport::Usb { handle, ep_out, .. } => {
                let mut off = 0;
                while off < data.len() {
                    let n = handle.write_bulk(*ep_out, &data[off..], self.timeout)
                        .context("bulk write")?;
                    if n == 0 { bail!("bulk write returned 0"); }
                    off += n;
                }
            }
            Transport::Serial(port) => {
                port.write_all(data).context("serial write")?;
            }
        }
        Ok(())
    }

    fn read_exact(&mut self, buf: &mut [u8]) -> Result<()> {
        let mut i = 0;
        while i < buf.len() {
            if let Some(b) = self.rbuf.pop_front() {
                buf[i] = b; i += 1; continue;
            }
            let mut tmp = [0u8; 4096];
            let n = match &mut self.transport {
                Transport::Usb { handle, ep_in, .. } => {
                    handle.read_bulk(*ep_in, &mut tmp, self.timeout)
                        .context("bulk read (timeout?)")?
                }
                Transport::Serial(port) => {
                    port.read(&mut tmp).context("serial read (timeout?)")?
                }
            };
            if n == 0 { bail!("device read returned 0 bytes"); }
            self.rbuf.extend(&tmp[..n]);
        }
        Ok(())
    }

    fn set_timeout(&mut self, t: Duration) {
        self.timeout = t;
        if let Transport::Serial(port) = &mut self.transport {
            let _ = port.set_timeout(t);
        }
    }

    fn send(&mut self, cmd: u8, payload: &[u8]) -> Result<()> {
        let len = payload.len() as u32;
        let mut hdr = [0u8; 5];
        hdr[0] = cmd;
        hdr[1..5].copy_from_slice(&len.to_le_bytes());
        self.write_all(&hdr).context("write header")?;
        if !payload.is_empty() {
            self.write_all(payload).context("write payload")?;
        }
        Ok(())
    }

    fn recv(&mut self) -> Result<Vec<u8>> {
        let mut hdr = [0u8; 5];
        self.read_exact(&mut hdr).context("read response header (timeout?)")?;
        let status = hdr[0];
        let len = u32::from_le_bytes(hdr[1..5].try_into().unwrap()) as usize;
        let mut payload = vec![0u8; len];
        if len > 0 {
            self.read_exact(&mut payload).context("read response payload")?;
        }
        if status == STATUS_ERR {
            let msg = String::from_utf8_lossy(&payload).to_string();
            bail!("device error: {}", if msg.is_empty() { "ERR" } else { &msg });
        }
        if status != STATUS_OK {
            bail!("unexpected status byte: 0x{status:02X}");
        }
        Ok(payload)
    }

    fn cmd(&mut self, cmd: u8, payload: &[u8]) -> Result<Vec<u8>> {
        self.send(cmd, payload)?;
        self.recv()
    }

    pub fn ping(&mut self) -> Result<()> {
        self.cmd(CMD_PING, &[])?;
        Ok(())
    }

    pub fn disk_info(&mut self) -> Result<[u8; 512]> {
        let data = self.cmd(CMD_DISK_INFO, &[])?;
        if data.len() < 512 {
            bail!("disk_info: short response ({} bytes)", data.len());
        }
        let mut buf = [0u8; 512];
        buf.copy_from_slice(&data[..512]);
        Ok(buf)
    }

    pub fn disk_format(&mut self) -> Result<()> {
        self.cmd(CMD_DISK_FORMAT, &[])?;
        Ok(())
    }

    /// Begin uploading a song. `audio_blocks` = audio block count (recorded in
    /// the catalog); `lvl_blocks` = baked VU-level blocks that follow the audio
    /// in the upload stream. Returns catalog index.
    pub fn song_begin(&mut self, name: &[u8; 24], audio_blocks: u32, lvl_blocks: u32, bpm: Option<u16>) -> Result<u16> {
        // The optional trailing BPM preserves compatibility with firmware
        // that only consumes the original 28/32-byte SONG_BEGIN payload.
        let mut payload = Vec::with_capacity(if bpm.is_some() { 34 } else { 32 });
        payload.extend_from_slice(name);
        payload.extend_from_slice(&audio_blocks.to_le_bytes());
        payload.extend_from_slice(&lvl_blocks.to_le_bytes());
        if let Some(value) = bpm {
            payload.extend_from_slice(&value.to_le_bytes());
        }
        let resp = self.cmd(CMD_SONG_BEGIN, &payload)?;
        if resp.len() < 2 {
            bail!("song_begin: short response");
        }
        Ok(u16::from_le_bytes(resp[0..2].try_into().unwrap()))
    }

    pub fn song_block(&mut self, block: &[u8; 512]) -> Result<()> {
        self.cmd(CMD_SONG_BLOCK, block.as_ref())?;
        Ok(())
    }

    /// Send N blocks in one round trip.
    /// Protocol: CMD_SONG_MULTIBLOCK + count(2 LE) header, then raw N×512 bytes,
    /// then single ACK from firmware after all blocks written.
    pub fn song_multiblock(&mut self, blocks: &[[u8; 512]]) -> Result<()> {
        if blocks.is_empty() { return Ok(()); }
        let count = blocks.len() as u16;
        // Send command header (cmd + len=2 + count[2])
        let mut hdr = [0u8; 7];
        hdr[0] = CMD_SONG_MULTIBLOCK;
        hdr[1] = 2; // payload len LE: 2 bytes (just the count)
        hdr[5] = count as u8;
        hdr[6] = (count >> 8) as u8;
        // Coalesce header + all block data into ONE write so the host USB stack
        // pipelines full-size bulk transfers instead of 512-byte dribbles.
        let mut buf = Vec::with_capacity(hdr.len() + blocks.len() * 512);
        buf.extend_from_slice(&hdr);
        for block in blocks {
            buf.extend_from_slice(block.as_ref());
        }
        self.write_all(&buf).context("write multiblock")?;
        // One ACK for all blocks
        self.recv().context("multiblock ack")?;
        Ok(())
    }

    pub fn song_commit(&mut self) -> Result<()> {
        self.cmd(CMD_SONG_COMMIT, &[])?;
        Ok(())
    }

    /// Negotiate the experimental Stemware stock-TE fast album protocol.
    /// This deliberately rejects Marisko/SP1F firmware that lacks the capability.
    pub fn te_album_capabilities(&mut self) -> Result<()> {
        let data = self.cmd(CMD_TE_ALBUM_CAPABILITIES, &[])?;
        if data.len() != 8 {
            bail!("TE album capabilities: expected 8 bytes, got {}", data.len());
        }
        let version = data[0];
        let max_batch = u16::from_le_bytes([data[1], data[2]]);
        let block_size = u16::from_le_bytes([data[3], data[4]]);
        let sector_size = u16::from_le_bytes([data[5], data[6]]);
        let flags = data[7];
        if version != 1 || max_batch != 96 || block_size != 512 ||
           sector_size != 8192 || flags & 0x03 != 0x03 {
            bail!("incompatible TE album protocol capabilities: version={version}, batch={max_batch}, block={block_size}, sector={sector_size}, flags=0x{flags:02X}");
        }
        Ok(())
    }

    pub fn te_album_begin(&mut self, total_sectors: u32) -> Result<()> {
        self.set_timeout(Duration::from_secs(30));
        let result = self.cmd(CMD_TE_ALBUM_BEGIN, &total_sectors.to_le_bytes()).map(|_| ());
        self.set_timeout(Duration::from_secs(10));
        result.context("begin stock TE album transfer")
    }

    /// Send one CRC32-protected batch of sequential 512-byte blocks.
    pub fn te_album_batch(&mut self, count: u16, crc32: u32, data: &[u8]) -> Result<()> {
        if count == 0 || count > 96 || data.len() != count as usize * 512 {
            bail!("invalid TE album batch: count={count}, data bytes={}", data.len());
        }
        let mut frame = Vec::with_capacity(11 + data.len());
        frame.push(CMD_TE_ALBUM_BATCH);
        frame.extend_from_slice(&6u32.to_le_bytes());
        frame.extend_from_slice(&count.to_le_bytes());
        frame.extend_from_slice(&crc32.to_le_bytes());
        frame.extend_from_slice(data);
        self.set_timeout(Duration::from_secs(30));
        let result = (|| {
            self.write_all(&frame).context("write TE album batch")?;
            self.recv().context("TE album batch ACK")?;
            Ok(())
        })();
        self.set_timeout(Duration::from_secs(10));
        result
    }

    /// Publish the 8192-byte metadata/root sector after the data extent.
    pub fn te_album_commit(&mut self, metadata: &[u8; 8192]) -> Result<()> {
        let mut frame = Vec::with_capacity(5 + metadata.len());
        frame.push(CMD_TE_ALBUM_COMMIT);
        frame.extend_from_slice(&(metadata.len() as u32).to_le_bytes());
        frame.extend_from_slice(metadata);
        self.set_timeout(Duration::from_secs(30));
        let result = (|| {
            self.write_all(&frame).context("write TE album metadata")?;
            self.recv().context("TE album commit ACK")?;
            Ok(())
        })();
        self.set_timeout(Duration::from_secs(10));
        result
    }

    pub fn te_album_abort(&mut self) -> Result<()> {
        self.cmd(CMD_TE_ALBUM_ABORT, &[])?;
        Ok(())
    }

    pub fn song_remove(&mut self, idx: u16) -> Result<()> {
        self.cmd(CMD_SONG_REMOVE, &idx.to_le_bytes())?;
        Ok(())
    }

    /// Read catalog (4096 bytes = 8 × 512-byte catalog blocks).
    pub fn catalog_read(&mut self) -> Result<Vec<u8>> {
        // Use longer timeout — 4096 bytes at CDC ACM speeds takes a moment
        self.set_timeout(Duration::from_secs(30));
        let data = self.cmd(CMD_CATALOG_READ, &[])?;
        self.set_timeout(Duration::from_secs(10));
        if data.len() < 4096 {
            bail!("catalog_read: short response ({} bytes)", data.len());
        }
        Ok(data)
    }
}
