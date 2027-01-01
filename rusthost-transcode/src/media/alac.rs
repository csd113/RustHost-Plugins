//! `OxideAV` supplies the verified MP4 packets and clock. `WaveGraph`
//! decodes one independent lossless frame into caller-bounded planes.

use super::{Result, bad_track};
use oxideav_core::{AudioFrame, CodecId, CodecParameters, Decoder, Error, Frame, Packet, TimeBase};
use wavegraph_alac::AlacFrameDecoder;

pub(super) fn samples(packet: &Packet, rate: u32) -> Result<u32> {
    packet
        .duration
        .and_then(|n| {
            packet
                .time_base
                .rescale_checked(n, TimeBase::from_rate(rate))
        })
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&n| n > 0)
        .ok_or_else(bad_track)
}

pub(super) fn decoder(params: &CodecParameters) -> Result<Box<dyn Decoder>> {
    let codec = AlacFrameDecoder::try_new(&params.extradata).map_err(|_e| bad_track())?;
    let spec = codec.spec();
    if !(1..=2).contains(&spec.channels) || codec.max_frames() > 48_000 {
        return Err(bad_track());
    }
    Ok(Box::new(Alac {
        id: params.codec_id.clone(),
        planes: vec![vec![0; codec.max_frames()]; spec.channels],
        codec,
        pending: None,
    }))
}

struct Alac {
    id: CodecId,
    planes: Vec<Vec<i32>>,
    codec: AlacFrameDecoder,
    pending: Option<AudioFrame>,
}

impl Decoder for Alac {
    fn codec_id(&self) -> &CodecId {
        &self.id
    }

    fn send_packet(&mut self, packet: &Packet) -> oxideav_core::Result<()> {
        let bad = || Error::invalid("Invalid ALAC frame");
        let n = match self.planes.as_mut_slice() {
            [mono] => self.codec.decode_into(&packet.data, &mut [mono]),
            [left, right] => self.codec.decode_into(&packet.data, &mut [left, right]),
            _ => return Err(bad()),
        }
        .map_err(|_e| bad())?;
        let expected = samples(packet, self.codec.spec().rate).map_err(|_e| bad())?;
        if u32::try_from(n) != Ok(expected) {
            return Err(bad());
        }
        let mut data = Vec::with_capacity(n * self.planes.len() * 2);
        for i in 0..n {
            for plane in &self.planes {
                // WaveGraph returns signed left-aligned i32. Retain the
                // high 16 bits for the common waveform sample scale.
                let [_, _, lo, hi] = plane.get(i).ok_or_else(bad)?.to_le_bytes();
                data.extend([lo, hi]);
            }
        }
        self.pending = Some(AudioFrame {
            samples: expected,
            pts: packet.pts,
            data: vec![data],
        });
        Ok(())
    }

    fn receive_frame(&mut self) -> oxideav_core::Result<Frame> {
        self.pending.take().map(Frame::Audio).ok_or(Error::NeedMore)
    }

    fn flush(&mut self) -> oxideav_core::Result<()> {
        Ok(())
    }
}
