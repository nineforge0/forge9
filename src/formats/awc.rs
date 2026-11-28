//! AWC audio containers (`ADAT` magic): stream table, chunk table and stream formats.
//!
//! Header, little-endian, offsets from the magic:
//! `ADAT`, u16 version, u16 flags, u32 stream count, u32 header size, then the
//! optional tables chosen by flags (0x40: one u32; 0x01: u16 per stream;
//! 0x20: u32 per stream plus one), one u32 per stream (id in bits 0..28, chunk
//! count in bits 29..31) and one u64 per chunk (offset bits 0..27, size bits
//! 28..55, tag bits 56..63).

use anyhow::{bail, Result};
use super::{u16_at, u32_at, u64_at};

pub const TAG_DATA: u8 = 0x55;
pub const TAG_FORMAT: u8 = 0x76;
pub const TAG_MULTI_FORMAT: u8 = 0x48;
pub const TAG_SEEK: u8 = 0xA3;
pub const TAG_PEAK: u8 = 0x36;

#[derive(Debug, Clone)]
pub struct Awc {
    pub version: u16,
    pub flags: u16,
    pub header_size: u32,
    pub streams: Vec<Stream>,
}

#[derive(Debug, Clone)]
pub struct Stream {
    pub id: u32,
    pub chunks: Vec<Chunk>,
    pub format: Option<Format>,
}

#[derive(Debug, Clone, Copy)]
pub struct Chunk {
    pub tag: u8,
    pub offset: u32,
    pub size: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct Format {
    /// Sample count, all channels together.
    pub samples: u32,
    /// The stored rate field; Opus data always runs at 48 kHz regardless.
    pub sample_rate: u16,
    pub codec: u8,
    pub channels: u8,
}

pub fn codec_name(codec: u8) -> &'static str {
    match codec {
        0x00 => "pcm16",
        0x02 => "pcm-f32",
        0x05 => "xma2",
        0x0B => "opus",
        _ => "unknown",
    }
}

pub fn tag_name(tag: u8) -> &'static str {
    match tag {
        TAG_DATA => "data",
        TAG_FORMAT => "format",
        TAG_MULTI_FORMAT => "multichannel-format",
        TAG_SEEK => "seek",
        TAG_PEAK => "peak",
        _ => "other",
    }
}

impl Stream {
    pub fn chunk(&self, tag: u8) -> Option<&Chunk> {
        self.chunks.iter().find(|c| c.tag == tag)
    }
}

pub fn parse(data: &[u8]) -> Result<Awc> {
    if !data.starts_with(b"ADAT") { bail!("not an AWC container (no ADAT magic)"); }
    let (Some(version), Some(flags), Some(count), Some(header_size)) =
        (u16_at(data, 4), u16_at(data, 6), u32_at(data, 8), u32_at(data, 12))
    else { bail!("truncated AWC header"); };
    let n = count as usize;
    if n > data.len() / 4 { bail!("implausible stream count {n}"); }

    let mut at = 0x10;
    if flags & 0x40 != 0 { at += 4; }
    if flags & 0x01 != 0 { at += 2 * n; }
    if flags & 0x20 != 0 { at += 4 * n + 4; }

    let mut streams = Vec::with_capacity(n);
    let mut chunk_at = at + 4 * n;
    for i in 0..n {
        let Some(info) = u32_at(data, at + 4 * i) else { bail!("truncated stream table"); };
        let mut chunks = Vec::new();
        for _ in 0..info >> 29 {
            let Some(word) = u64_at(data, chunk_at) else { bail!("truncated chunk table"); };
            chunks.push(Chunk {
                tag: (word >> 56) as u8,
                offset: (word & 0x0FFF_FFFF) as u32,
                size: ((word >> 28) & 0x0FFF_FFFF) as u32,
            });
            chunk_at += 8;
        }
        streams.push(Stream { id: info & 0x1FFF_FFFF, chunks, format: None });
    }
    if chunk_at != header_size as usize {
        bail!("AWC tables end at {chunk_at:#x}, header says {header_size:#x}");
    }

    // Single-stream formats live in the stream's own 0x76 chunk; a multichannel
    // stream's 0x48 chunk describes its chunkless sibling streams by id.
    let mut multi = Vec::new();
    for s in &mut streams {
        if let Some(c) = s.chunk(TAG_FORMAT) {
            let o = c.offset as usize;
            if let (Some(samples), Some(rate), Some(&[codec, channels])) =
                (u32_at(data, o), u16_at(data, o + 8), data.get(o + 0x1C..o + 0x1E))
            {
                s.format = Some(Format { samples, sample_rate: rate, codec, channels });
            }
        }
        if let Some(c) = s.chunk(TAG_MULTI_FORMAT) {
            let o = c.offset as usize;
            let channels = u32_at(data, o + 8).unwrap_or(0) as usize;
            for ch in 0..channels.min(64) {
                let e = o + 12 + 16 * ch;
                if let (Some(id), Some(samples), Some(rate), Some(&[codec, chans])) =
                    (u32_at(data, e), u32_at(data, e + 4), u16_at(data, e + 10), data.get(e + 12..e + 14))
                {
                    multi.push((id & 0x1FFF_FFFF, Format { samples, sample_rate: rate, codec, channels: chans }));
                }
            }
        }
    }
    for (id, format) in multi {
        if let Some(s) = streams.iter_mut().find(|s| s.id == id && s.format.is_none()) {
            s.format = Some(format);
        }
    }

    Ok(Awc { version, flags, header_size, streams })
}

/// Length-prefixed Opus packets from a data chunk, which is split into 2048-byte blocks.
pub fn opus_packets<'a>(data: &'a [u8], chunk: &Chunk) -> Vec<&'a [u8]> {
    let start = (chunk.offset as usize).min(data.len());
    let end = (start + chunk.size as usize).min(data.len());
    let mut packets = Vec::new();
    for block in data[start..end].chunks(2048) {
        let mut pos = 0;
        while pos + 2 <= block.len() {
            let len = u16::from_le_bytes([block[pos], block[pos + 1]]) as usize;
            pos += 2;
            if len == 0 || pos + len > block.len() { break; }
            packets.push(&block[pos..pos + len]);
            pos += len;
        }
    }
    packets
}

fn ogg_crc(buf: &[u8]) -> u32 {
    let mut crc = 0u32;
    for &b in buf {
        crc ^= u32::from(b) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 { (crc << 1) ^ 0x04C1_1DB7 } else { crc << 1 };
        }
    }
    crc
}

const OGG_SERIAL: u32 = 0x466F_7239;

fn ogg_page(out: &mut Vec<u8>, kind: u8, granule: i64, seq: u32, segs: &[u8], payload: &[u8]) {
    let start = out.len();
    out.extend_from_slice(b"OggS\0");
    out.push(kind);
    out.extend_from_slice(&granule.to_le_bytes());
    out.extend_from_slice(&OGG_SERIAL.to_le_bytes());
    out.extend_from_slice(&seq.to_le_bytes());
    out.extend_from_slice(&[0; 4]);
    out.push(segs.len() as u8);
    out.extend_from_slice(segs);
    out.extend_from_slice(payload);
    let crc = ogg_crc(&out[start..]);
    out[start + 22..start + 26].copy_from_slice(&crc.to_le_bytes());
}

/// Ogg Opus stream: OpusHead, OpusTags, then audio pages at 960 samples per packet.
// ponytail: a packet is never split across pages; fine for real Opus (<= 1275 bytes).
pub fn to_ogg_opus(packets: &[&[u8]], channels: u8, sample_rate: u32) -> Vec<u8> {
    let mut out = Vec::new();
    let mut head = b"OpusHead".to_vec();
    head.extend_from_slice(&[1, channels]);
    head.extend_from_slice(&312u16.to_le_bytes());
    head.extend_from_slice(&sample_rate.to_le_bytes());
    head.extend_from_slice(&[0, 0, 0]); // gain, mapping family 0
    ogg_page(&mut out, 0x02, 0, 0, &[head.len() as u8], &head);

    let vendor = b"forge9";
    let mut tags = b"OpusTags".to_vec();
    tags.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
    tags.extend_from_slice(vendor);
    tags.extend_from_slice(&0u32.to_le_bytes());
    ogg_page(&mut out, 0x00, 0, 1, &[tags.len() as u8], &tags);

    let (mut seq, mut granule) = (2u32, 0i64);
    let (mut segs, mut payload) = (Vec::<u8>::new(), Vec::<u8>::new());
    for (i, p) in packets.iter().enumerate() {
        let n = p.len() / 255 + 1; // a multiple of 255 needs a closing 0 segment
        if segs.len() + n > 255 {
            ogg_page(&mut out, 0x00, granule, seq, &segs, &payload);
            seq += 1;
            segs.clear();
            payload.clear();
        }
        segs.extend(std::iter::repeat(255).take(n - 1));
        segs.push((p.len() % 255) as u8);
        payload.extend_from_slice(p);
        granule += 960;
        if i + 1 == packets.len() {
            ogg_page(&mut out, 0x04, granule, seq, &segs, &payload);
        }
    }
    out
}

/// Export one Opus stream of an AWC as a playable `.opus` file.
pub fn export_stream(data: &[u8], stream: &Stream) -> Result<Vec<u8>> {
    let Some(format) = stream.format else { bail!("stream {:#x} has no format", stream.id) };
    if format.codec != 0x0B { bail!("stream {:#x} is {}, not opus", stream.id, codec_name(format.codec)); }
    let Some(chunk) = stream.chunk(TAG_DATA) else { bail!("stream {:#x} has no data chunk", stream.id) };
    let packets = opus_packets(data, chunk);
    Ok(to_ogg_opus(&packets, format.channels, u32::from(format.sample_rate)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_ogg_opus() {
        let mut d = vec![0u8; 0x800];
        let mut at = 0;
        for len in [3u16, 5, 300] {
            d[at..at + 2].copy_from_slice(&len.to_le_bytes());
            d[at + 2..at + 2 + len as usize].fill(0xAB);
            at += 2 + len as usize;
        }
        let s = Stream {
            id: 1,
            chunks: vec![Chunk { tag: TAG_DATA, offset: 0, size: 2048 }],
            format: Some(Format { samples: 2880, sample_rate: 48000, codec: 0x0B, channels: 1 }),
        };
        let ogg = export_stream(&d, &s).unwrap();
        assert!(ogg.starts_with(b"OggS"));
        assert_eq!(opus_packets(&d, &s.chunks[0]).len(), 3);
        assert_eq!(ogg.windows(6).filter(|w| w == b"OggS\0\x04").count(), 1); // one EOS page
        let mut bad = s.clone();
        bad.format.as_mut().unwrap().codec = 0;
        assert!(export_stream(&d, &bad).is_err());
    }

    fn chunk(tag: u8, offset: u64, size: u64) -> [u8; 8] {
        ((u64::from(tag) << 56) | (size << 28) | offset).to_le_bytes()
    }

    #[test]
    fn parses_single_opus_stream() {
        let mut d = Vec::new();
        d.extend_from_slice(b"ADAT");
        d.extend_from_slice(&1u16.to_le_bytes());
        d.extend_from_slice(&0xFF00u16.to_le_bytes());
        d.extend_from_slice(&1u32.to_le_bytes());
        d.extend_from_slice(&36u32.to_le_bytes());
        d.extend_from_slice(&(0x0ABCDEFu32 | (2 << 29)).to_le_bytes());
        d.extend_from_slice(&chunk(TAG_FORMAT, 36, 0x20));
        d.extend_from_slice(&chunk(TAG_DATA, 0x800, 0x1000));
        let mut fmt = [0u8; 0x20];
        fmt[0..4].copy_from_slice(&2000u32.to_le_bytes());
        fmt[8..10].copy_from_slice(&48000u16.to_le_bytes());
        fmt[0x1C] = 0x0B;
        fmt[0x1D] = 1;
        d.extend_from_slice(&fmt);

        let awc = parse(&d).unwrap();
        assert_eq!(awc.streams.len(), 1);
        let s = &awc.streams[0];
        assert_eq!(s.id, 0x0ABCDEF);
        assert_eq!(s.chunk(TAG_DATA).unwrap().size, 0x1000);
        let f = s.format.unwrap();
        assert_eq!((f.samples, f.sample_rate, codec_name(f.codec), f.channels), (2000, 48000, "opus", 1));

        d[12] = 44; // header size no longer matches the tables
        assert!(parse(&d).is_err());
    }
}
