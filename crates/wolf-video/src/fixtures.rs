//! Videos built in code, for this crate's tests and those of the crates that play them.

#![allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)] // tiny synthetic sizes

use ogg::writing::{PacketWriteEndInfo, PacketWriter};

/// Writes bits most significant first.
#[derive(Default)]
pub(crate) struct BitWriter {
    pub(crate) bytes: Vec<u8>,
    pub(crate) used: usize,
}

impl BitWriter {
    pub(crate) fn put(&mut self, value: u64, count: u32) -> &mut Self {
        for shift in (0..count).rev() {
            if self.used.is_multiple_of(8) {
                self.bytes.push(0);
            }
            let bit = u8::try_from((value >> shift) & 1).unwrap();
            let last = self.bytes.len() - 1;
            self.bytes[last] |= bit << (7 - self.used % 8);
            self.used += 1;
        }
        self
    }

    pub(crate) fn finish(self) -> Vec<u8> {
        self.bytes
    }
}

fn magic(writer: &mut BitWriter, kind: u8) {
    writer.put(u64::from(kind), 8);
    for byte in b"theora" {
        writer.put(u64::from(*byte), 8);
    }
}

/// The identification header of a 16x16 picture at 30 frames per second.
pub(crate) fn info_packet(pixel_format: u64) -> Vec<u8> {
    let mut w = BitWriter::default();
    magic(&mut w, 0x80);
    w.put(3, 8).put(2, 8).put(1, 8);
    w.put(1, 16).put(1, 16); // one macroblock
    w.put(16, 24).put(16, 24).put(0, 8).put(0, 8);
    w.put(30, 32).put(1, 32);
    w.put(1, 24).put(1, 24).put(0, 8);
    w.put(0, 24)
        .put(0, 6)
        .put(6, 5)
        .put(pixel_format, 2)
        .put(0, 3);
    w.finish()
}

fn comment_packet() -> Vec<u8> {
    let mut w = BitWriter::default();
    magic(&mut w, 0x81);
    w.put(0, 32).put(0, 32);
    w.finish()
}

/// A complete tree of depth five: token `n` is the code of its five bits.
fn put_full_tree(w: &mut BitWriter, depth: u32, prefix: u64) {
    if depth == 5 {
        w.put(1, 1).put(prefix, 5);
    } else {
        w.put(0, 1);
        put_full_tree(w, depth + 1, prefix << 1);
        put_full_tree(w, depth + 1, (prefix << 1) | 1);
    }
}

/// A setup header with no loop filtering, one base matrix (all 16) and
/// scales of 100, so every coefficient is multiplied by 64.
pub(crate) fn setup_packet() -> Vec<u8> {
    setup_packet_with(|_| 16)
}

/// [`setup_packet`] with base matrix entry `index` (natural order) of `base(index)`.
pub(crate) fn setup_packet_with(base: impl Fn(u64) -> u64) -> Vec<u8> {
    let mut w = BitWriter::default();
    magic(&mut w, 0x82);
    w.put(0, 3); // loop limits of 0 bits: all zero
    w.put(6, 4);
    for _ in 0..64 {
        w.put(100, 7);
    }
    w.put(6, 4);
    for _ in 0..64 {
        w.put(100, 7);
    }
    w.put(0, 9); // one base matrix
    for index in 0..64 {
        w.put(base(index), 8);
    }
    // The first list is explicit: one range of 63 quantizers (62 + 1 in six
    // bits); a matrix index takes no bits with a single base matrix. The
    // others copy their predecessor.
    w.put(62, 6);
    for slot in 1..6 {
        w.put(0, 1);
        if slot >= 3 {
            w.put(0, 1);
        }
    }
    for _ in 0..80 {
        put_full_tree(&mut w, 0, 0);
    }
    w.finish()
}

/// A key frame whose luma blocks have DC residuals +6, +1, +1, +1 (coded
/// order) and whose chroma blocks are empty.
pub(crate) fn intra_packet() -> Vec<u8> {
    let mut w = BitWriter::default();
    w.put(0, 1).put(0, 1).put(10, 6).put(0, 1).put(0, 3);
    w.put(0, 4).put(0, 4);
    w.put(16, 5).put(0, 1);
    for _ in 0..3 {
        w.put(9, 5);
    }
    w.put(0, 5).put(0, 5);
    w.put(0, 4).put(0, 4);
    w.put(3, 5).put(0, 2);
    w.finish()
}

/// An inter frame that codes the four luma blocks with `INTER_MV` and the
/// vector (+2, -2) half pixels, which is (+1, -1) whole pixels.
pub(crate) fn inter_packet() -> Vec<u8> {
    let mut w = BitWriter::default();
    w.put(0, 1).put(1, 1).put(10, 6).put(0, 1);
    w.put(0, 1).put(0b10, 2).put(1, 1); // no partial superblocks
    w.put(1, 1).put(0, 1).put(0b10, 2).put(0, 1); // luma superblock fully coded
    w.put(7, 3).put(2, 3);
    w.put(0, 1).put(0b0110, 4).put(0b0111, 4);
    w.put(0, 4).put(0, 4);
    w.put(3, 5).put(0, 2);
    w.put(0, 4).put(0, 4);
    w.finish()
}

pub(crate) fn ogg_file(frames: &[Vec<u8>], granules: &[u64]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut writer = PacketWriter::new(&mut out);
        let serial = 7;
        writer
            .write_packet(info_packet(0), serial, PacketWriteEndInfo::EndPage, 0)
            .unwrap();
        writer
            .write_packet(
                comment_packet(),
                serial,
                PacketWriteEndInfo::NormalPacket,
                0,
            )
            .unwrap();
        writer
            .write_packet(setup_packet(), serial, PacketWriteEndInfo::EndPage, 0)
            .unwrap();
        for (index, frame) in frames.iter().enumerate() {
            let end = if index + 1 == frames.len() {
                PacketWriteEndInfo::EndStream
            } else {
                PacketWriteEndInfo::EndPage
            };
            writer
                .write_packet(frame.clone(), serial, end, granules[index])
                .unwrap();
        }
    }
    out
}

/// Three frames: key, inter with motion, and a dropped (empty) one.
pub fn sample_file() -> Vec<u8> {
    ogg_file(
        &[intra_packet(), inter_packet(), Vec::new()],
        &[1 << 6, (1 << 6) | 1, (1 << 6) | 2],
    )
}

fn le16(value: u16) -> [u8; 2] {
    value.to_le_bytes()
}

fn le32(value: u32) -> [u8; 4] {
    value.to_le_bytes()
}

/// A RIFF chunk: tag, little-endian size, payload and the pad byte of an odd size.
pub(crate) fn chunk(tag: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = tag.to_vec();
    out.extend(le32(payload.len() as u32));
    out.extend(payload);
    if payload.len() % 2 == 1 {
        out.push(0);
    }
    out
}

/// A RIFF list chunk: `LIST`, its size, the list type and the children.
fn list(kind: &[u8; 4], children: &[Vec<u8>]) -> Vec<u8> {
    let mut payload = kind.to_vec();
    for child in children {
        payload.extend(child);
    }
    chunk(b"LIST", &payload)
}

/// One uncompressed frame of `width` x `height` pixels at `bit_count` bits, stored bottom-up
/// with rows padded to four bytes. The top-down pixel at `(x, y)` of frame `f` is
/// `rgb = (10 * x + f, 20 * y, 100 + f)` with `alpha`.
pub(crate) fn dib_frame(
    width: usize,
    height: usize,
    bit_count: usize,
    f: usize,
    alpha: u8,
) -> Vec<u8> {
    let bytes_per_pixel = bit_count / 8;
    let stride = (width * bytes_per_pixel).div_ceil(4) * 4;
    let mut out = Vec::new();
    for row in 0..height {
        let y = height - 1 - row;
        let mut line = Vec::new();
        for x in 0..width {
            line.extend([(100 + f) as u8, (20 * y) as u8, (10 * x + f) as u8]);
            if bytes_per_pixel == 4 {
                line.push(alpha);
            }
        }
        line.resize(stride, 0);
        out.extend(line);
    }
    out
}

pub(crate) struct Avi {
    pub(crate) width: usize,
    pub(crate) height: usize,
    pub(crate) bit_count: usize,
    pub(crate) compression: u32,
    /// The frame payloads, each in a `00db` chunk.
    pub(crate) frames: Vec<Vec<u8>>,
    pub(crate) fps: u32,
    /// Whether the frames sit in a `LIST rec ` group inside `movi`.
    pub(crate) grouped: bool,
    /// A stream that is not video, placed before the video stream.
    pub(crate) with_audio_stream: bool,
}

impl Avi {
    pub(crate) fn new(
        width: usize,
        height: usize,
        bit_count: usize,
        frames: usize,
        alpha: u8,
    ) -> Self {
        Self {
            width,
            height,
            bit_count,
            compression: 0,
            frames: (0..frames)
                .map(|f| dib_frame(width, height, bit_count, f, alpha))
                .collect(),
            fps: 10,
            grouped: false,
            with_audio_stream: false,
        }
    }

    pub(crate) fn build(&self) -> Vec<u8> {
        let mut avih = Vec::new();
        avih.extend(le32(1_000_000 / self.fps)); // microseconds per frame
        avih.extend([0; 12]); // max bytes/s, padding, flags
        avih.extend(le32(self.frames.len() as u32));
        avih.extend([0; 4]); // initial frames
        avih.extend(le32(self.with_audio_stream as u32 + 1)); // streams
        avih.extend([0; 4]); // suggested buffer size
        avih.extend(le32(self.width as u32));
        avih.extend(le32(self.height as u32));
        avih.extend([0; 16]);

        let mut strh = b"vids".to_vec();
        strh.extend(b"DIB ");
        strh.extend([0; 8]); // flags, priority, language
        strh.extend(le32(0)); // initial frames
        strh.extend(le32(1)); // scale
        strh.extend(le32(self.fps)); // rate
        strh.extend(le32(0)); // start
        strh.extend(le32(self.frames.len() as u32));
        strh.extend([0; 20]);

        let mut strf = Vec::new();
        strf.extend(le32(40));
        strf.extend((self.width as i32).to_le_bytes());
        strf.extend((self.height as i32).to_le_bytes());
        strf.extend(le16(1));
        strf.extend(le16(self.bit_count as u16));
        strf.extend(le32(self.compression));
        strf.extend([0; 20]);

        let mut streams = Vec::new();
        let video_index = usize::from(self.with_audio_stream);
        if self.with_audio_stream {
            let mut audio_strh = b"auds".to_vec();
            audio_strh.resize(56, 0);
            streams.push(list(
                b"strl",
                &[chunk(b"strh", &audio_strh), chunk(b"strf", &[1, 0, 1, 0])],
            ));
        }
        streams.push(list(
            b"strl",
            &[chunk(b"strh", &strh), chunk(b"strf", &strf)],
        ));
        let mut hdrl_children = vec![chunk(b"avih", &avih)];
        hdrl_children.extend(streams);

        let id = format!("{video_index:02}db");
        let id: [u8; 4] = id.as_bytes().try_into().unwrap();
        let mut movi_children = Vec::new();
        if self.with_audio_stream {
            movi_children.push(chunk(b"00wb", &[7; 6]));
        }
        let video_chunks: Vec<Vec<u8>> = self.frames.iter().map(|f| chunk(&id, f)).collect();
        if self.grouped {
            movi_children.push(list(b"rec ", &video_chunks));
        } else {
            movi_children.extend(video_chunks);
        }

        let mut body = b"AVI ".to_vec();
        body.extend(list(b"hdrl", &hdrl_children));
        body.extend(list(b"movi", &movi_children));
        let mut file = b"RIFF".to_vec();
        file.extend(le32(body.len() as u32));
        file.extend(body);
        file
    }
}

/// A ten-frame, ten-fps (one second) uncompressed 3 x 2 AVI with no sound.
pub fn sample_avi() -> Vec<u8> {
    Avi::new(3, 2, 24, 10, 255).build()
}

fn mp4_box(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = le32_be(payload.len() as u32 + 8).to_vec();
    out.extend(kind);
    out.extend(payload);
    out
}

fn le32_be(value: u32) -> [u8; 4] {
    value.to_be_bytes()
}

/// A box that starts with a version byte and 24 flag bits.
fn full_box(kind: &[u8; 4], version_flags: u32, payload: &[u8]) -> Vec<u8> {
    let mut body = version_flags.to_be_bytes().to_vec();
    body.extend(payload);
    mp4_box(kind, &body)
}

fn be(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

/// One track of a synthetic file.
pub(crate) struct Track {
    pub(crate) handler: &'static [u8; 4],
    pub(crate) timescale: u32,
    /// The sample entry box that goes into `stsd`.
    pub(crate) entry: Vec<u8>,
    pub(crate) samples: Vec<Vec<u8>>,
    /// Decode-time delta of each sample.
    pub(crate) deltas: Vec<u32>,
    /// 1-based sync sample numbers; `None` leaves out `stss` (every sample is a sync sample).
    pub(crate) sync: Option<Vec<u32>>,
    /// Composition offsets; `None` leaves out `ctts`.
    pub(crate) offsets: Option<Vec<i32>>,
    pub(crate) samples_per_chunk: usize,
    pub(crate) wide_offsets: bool,
    /// `stz2` with 16-bit entries instead of `stsz`.
    pub(crate) compact_sizes: bool,
}

impl Track {
    pub(crate) fn stbl(&self, first_offset: u64) -> Vec<u8> {
        let stsd = full_box(b"stsd", 0, &[be(&[1]), self.entry.clone()].concat());
        // Runs of equal deltas.
        let mut runs: Vec<(u32, u32)> = Vec::new();
        for &delta in &self.deltas {
            match runs.last_mut() {
                Some((count, d)) if *d == delta => *count += 1,
                _ => runs.push((1, delta)),
            }
        }
        let stts = full_box(
            b"stts",
            0,
            &[
                be(&[runs.len() as u32]),
                runs.iter().flat_map(|&(c, d)| be(&[c, d])).collect(),
            ]
            .concat(),
        );
        let mut stbl = vec![stsd, stts];
        if let Some(sync) = &self.sync {
            stbl.push(full_box(
                b"stss",
                0,
                &[be(&[sync.len() as u32]), be(sync)].concat(),
            ));
        }
        if let Some(offsets) = &self.offsets {
            let mut payload = be(&[offsets.len() as u32]);
            for &offset in offsets {
                payload.extend(be(&[1, offset as u32]));
            }
            stbl.push(full_box(b"ctts", 1 << 24, &payload));
        }
        let spc = self.samples_per_chunk;
        let full = self.samples.len() / spc;
        let rest = self.samples.len() % spc;
        let mut stsc = vec![(1u32, spc as u32, 1u32)];
        if rest > 0 {
            stsc.push((full as u32 + 1, rest as u32, 1));
        }
        stbl.push(full_box(
            b"stsc",
            0,
            &[
                be(&[stsc.len() as u32]),
                stsc.iter().flat_map(|&(a, b, c)| be(&[a, b, c])).collect(),
            ]
            .concat(),
        ));
        if self.compact_sizes {
            let mut payload = vec![0, 0, 0, 16];
            payload.extend(be(&[self.samples.len() as u32]));
            for sample in &self.samples {
                payload.extend((sample.len() as u16).to_be_bytes());
            }
            stbl.push(full_box(b"stz2", 0, &payload));
        } else {
            let mut payload = be(&[0, self.samples.len() as u32]);
            for sample in &self.samples {
                payload.extend(be(&[sample.len() as u32]));
            }
            stbl.push(full_box(b"stsz", 0, &payload));
        }
        // Chunk offsets: the samples of a chunk follow each other in `mdat`.
        let mut offsets = Vec::new();
        let mut at = first_offset;
        for (i, sample) in self.samples.iter().enumerate() {
            if i % spc == 0 {
                offsets.push(at);
            }
            at += sample.len() as u64;
        }
        if self.wide_offsets {
            let mut payload = be(&[offsets.len() as u32]);
            for offset in offsets {
                payload.extend(offset.to_be_bytes());
            }
            stbl.push(full_box(b"co64", 0, &payload));
        } else {
            let mut payload = be(&[offsets.len() as u32]);
            for offset in offsets {
                payload.extend(be(&[offset as u32]));
            }
            stbl.push(full_box(b"stco", 0, &payload));
        }
        mp4_box(b"stbl", &stbl.concat())
    }

    pub(crate) fn trak(&self, id: u32, first_offset: u64) -> Vec<u8> {
        let duration: u32 = self.deltas.iter().sum();
        let tkhd = full_box(
            b"tkhd",
            3,
            &[
                be(&[0, 0, id, 0, duration, 0, 0, 0, 0x0001_0000]),
                vec![0; 2 + 2 + 36],
                be(&[0, 0]),
            ]
            .concat(),
        );
        let mdhd = full_box(
            b"mdhd",
            0,
            &[
                be(&[0, 0, self.timescale, duration]),
                vec![0x55, 0xC4, 0, 0],
            ]
            .concat(),
        );
        let hdlr = full_box(
            b"hdlr",
            0,
            &[be(&[0]), self.handler.to_vec(), vec![0; 12], vec![0]].concat(),
        );
        let media_header = if self.handler == b"vide" {
            full_box(b"vmhd", 1, &[0; 8])
        } else {
            full_box(b"smhd", 0, &[0; 4])
        };
        let dinf = mp4_box(
            b"dinf",
            &full_box(b"dref", 0, &[be(&[1]), full_box(b"url ", 1, &[])].concat()),
        );
        let minf = mp4_box(
            b"minf",
            &[media_header, dinf, self.stbl(first_offset)].concat(),
        );
        let mdia = mp4_box(b"mdia", &[mdhd, hdlr, minf].concat());
        mp4_box(b"trak", &[tkhd, mdia].concat())
    }
}

/// A file with an `ftyp`, an `mdat` that holds the samples of every track in order and a
/// `moov` after it.
pub(crate) fn mp4_file(tracks: &[Track]) -> Vec<u8> {
    let ftyp = mp4_box(
        b"ftyp",
        &[b"isom".to_vec(), be(&[0x200]), b"isom".to_vec()].concat(),
    );
    let mdat_payload: Vec<u8> = tracks
        .iter()
        .flat_map(|t| t.samples.iter().flatten().copied())
        .collect();
    let mdat = mp4_box(b"mdat", &mdat_payload);
    let mut at = ftyp.len() as u64 + 8;
    let mut traks = Vec::new();
    for (i, track) in tracks.iter().enumerate() {
        traks.push(track.trak(i as u32 + 1, at));
        at += track.samples.iter().map(|s| s.len() as u64).sum::<u64>();
    }
    let mvhd = full_box(
        b"mvhd",
        0,
        &[
            be(&[0, 0, 1000, 0, 0x0001_0000, 0x0100_0000]),
            vec![0; 6],
            vec![0; 36],
            vec![0; 24],
            be(&[tracks.len() as u32 + 1]),
        ]
        .concat(),
    );
    let moov = mp4_box(b"moov", &[vec![mvhd], traks].concat().concat());
    [ftyp, mdat, moov].concat()
}

pub(crate) const FRAME_SIZE: usize = 32;

/// Encodes one solid grey frame per entry of `lumas` and returns the access units (Annex-B).
pub(crate) fn encode_flat_frames(lumas: &[u8]) -> Vec<Vec<u8>> {
    use rusty_h264_common::types::YuvFrame;
    use rusty_h264_encoder::{Encoder, EncoderConfig};
    let mut config = EncoderConfig::new(FRAME_SIZE, FRAME_SIZE);
    config.gop_size = 4;
    config.bframes = 0;
    config.mbtree = false;
    config.scenecut = 0;
    let mut encoder = Encoder::new(config).unwrap();
    let mut stream = Vec::new();
    for &luma in lumas {
        let frame = YuvFrame {
            width: FRAME_SIZE,
            height: FRAME_SIZE,
            y: vec![luma; FRAME_SIZE * FRAME_SIZE],
            u: vec![128; FRAME_SIZE * FRAME_SIZE / 4],
            v: vec![128; FRAME_SIZE * FRAME_SIZE / 4],
        };
        stream.extend(encoder.encode(&frame));
    }
    stream.extend(encoder.flush());
    rusty_h264_decoder::split_access_units(&stream)
        .into_iter()
        .map(<[u8]>::to_vec)
        .collect()
}

/// The NAL units of an Annex-B access unit, without their start codes.
fn nal_units(annex_b: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= annex_b.len() {
        if annex_b[i..i + 3] == [0, 0, 1] {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut nals = Vec::new();
    for (k, &start) in starts.iter().enumerate() {
        let mut end = starts.get(k + 1).map_or(annex_b.len(), |next| next - 3);
        while end > start && annex_b[end - 1] == 0 {
            end -= 1;
        }
        nals.push(&annex_b[start..end]);
    }
    nals
}

/// The `avcC` payload, the AVCC samples and the 1-based sync sample numbers of `units`.
fn avcc_samples(units: &[Vec<u8>]) -> (Vec<u8>, Vec<Vec<u8>>, Vec<u32>) {
    let (mut sps, mut pps) = (Vec::new(), Vec::new());
    let mut samples = Vec::new();
    let mut sync = Vec::new();
    for (index, unit) in units.iter().enumerate() {
        let mut sample = Vec::new();
        for nal in nal_units(unit) {
            match nal[0] & 0x1F {
                7 => sps = nal.to_vec(),
                8 => pps = nal.to_vec(),
                kind => {
                    if kind == 5 && !sync.contains(&(index as u32 + 1)) {
                        sync.push(index as u32 + 1);
                    }
                    sample.extend((nal.len() as u32).to_be_bytes());
                    sample.extend(nal);
                }
            }
        }
        samples.push(sample);
    }
    let mut avcc = vec![1, sps[1], sps[2], sps[3], 0xFF, 0xE1];
    avcc.extend((sps.len() as u16).to_be_bytes());
    avcc.extend(&sps);
    avcc.push(1);
    avcc.extend((pps.len() as u16).to_be_bytes());
    avcc.extend(&pps);
    (avcc, samples, sync)
}

fn avc1_entry(avcc: &[u8]) -> Vec<u8> {
    let mut entry = vec![0; 6];
    entry.extend([0, 1]); // data reference index
    entry.extend([0; 16]);
    entry.extend((FRAME_SIZE as u16).to_be_bytes());
    entry.extend((FRAME_SIZE as u16).to_be_bytes());
    entry.extend(be(&[0x0048_0000, 0x0048_0000, 0]));
    entry.extend([0, 1]); // frame count
    entry.extend([0; 32]);
    entry.extend([0, 0x18, 0xFF, 0xFF]);
    entry.extend(mp4_box(b"avcC", avcc));
    mp4_box(b"avc1", &entry)
}

pub(crate) const LUMAS: [u8; 8] = [30, 60, 90, 120, 150, 180, 210, 240];

pub(crate) fn video_track(units: &[Vec<u8>]) -> Track {
    let (avcc, samples, sync) = avcc_samples(units);
    Track {
        handler: b"vide",
        timescale: 30_000,
        entry: avc1_entry(&avcc),
        deltas: vec![1000; samples.len()],
        samples,
        sync: Some(sync),
        offsets: None,
        samples_per_chunk: 1,
        wide_offsets: false,
        compact_sizes: false,
    }
}

/// One AAC-LC frame of mono silence, 32 bits: a single channel element (id 0, tag 0) with
/// gain 0, a long window with no scale-factor bands, no pulse, TNS or gain control, then the
/// end element (id 7).
const SILENT_AAC_FRAME: [u8; 4] = [0x00, 0x00, 0x00, 0x07];

fn mp4a_entry() -> Vec<u8> {
    let mut entry = vec![0; 6];
    entry.extend([0, 1]);
    entry.extend([0; 8]);
    entry.extend([0, 1, 0, 16, 0, 0, 0, 0]); // channels, sample size, predefined, reserved
    entry.extend(be(&[44_100 << 16]));
    let mut esds = vec![0x03, 0x19, 0, 0, 0];
    esds.extend([0x04, 0x11, 0x40, 0x15, 0, 0, 0]);
    esds.extend(be(&[0, 0]));
    esds.extend([0x05, 0x02, 0x12, 0x08]);
    esds.extend([0x06, 0x01, 0x02]);
    entry.extend(full_box(b"esds", 0, &esds));
    mp4_box(b"mp4a", &entry)
}

pub(crate) fn audio_track(frames: usize) -> Track {
    Track {
        handler: b"soun",
        timescale: 44_100,
        entry: mp4a_entry(),
        samples: vec![SILENT_AAC_FRAME.to_vec(); frames],
        deltas: vec![1024; frames],
        sync: None,
        offsets: None,
        samples_per_chunk: 2,
        wide_offsets: false,
        compact_sizes: false,
    }
}

/// A 32 x 32 MP4 of eight frames at 30 fps (266 ms) with a mono 44.1 kHz AAC track of five
/// silent frames (5120 samples).
pub fn sample_mp4() -> Vec<u8> {
    let units = encode_flat_frames(&LUMAS);
    mp4_file(&[video_track(&units), audio_track(5)])
}
