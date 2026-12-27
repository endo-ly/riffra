//! Binary frames carried by a Host output stream.

/// Bytes of the little-endian header that precedes each output block's samples.
pub const OUTPUT_BLOCK_HEADER_BYTES: usize = 16;

/// Bytes of one interleaved stereo 16-bit sample frame.
const OUTPUT_SAMPLE_FRAME_BYTES: usize = 4;

/// Payload of an empty keepalive frame.
pub const OUTPUT_KEEPALIVE_PAYLOAD: &[u8] = &[];

/// Payload of the notice that another listener replaced this connection.
pub const OUTPUT_REPLACED_PAYLOAD: &[u8] = &[1];

/// One block of the Host's final output, in wire format.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OutputBlock {
    pub sample_rate: u32,
    pub clock_generation: u32,
    pub audio_clock_sample: u64,
    /// 16-bit little-endian interleaved stereo samples.
    samples: Vec<u8>,
}

impl OutputBlock {
    /// Creates a block whose samples are complete stereo 16-bit frames.
    ///
    /// # Errors
    ///
    /// Returns [`OutputFrameError::InvalidSampleLength`] when `samples` is not
    /// a whole number of stereo 16-bit frames.
    pub fn new(
        sample_rate: u32,
        clock_generation: u32,
        audio_clock_sample: u64,
        samples: Vec<u8>,
    ) -> Result<Self, OutputFrameError> {
        if !samples.len().is_multiple_of(OUTPUT_SAMPLE_FRAME_BYTES) {
            return Err(OutputFrameError::InvalidSampleLength(samples.len()));
        }
        Ok(Self {
            sample_rate,
            clock_generation,
            audio_clock_sample,
            samples,
        })
    }

    /// Encodes the 16-byte header and samples into one output frame payload.
    pub fn encode_payload(&self) -> Vec<u8> {
        let mut payload = Vec::with_capacity(OUTPUT_BLOCK_HEADER_BYTES + self.samples.len());
        payload.extend_from_slice(&self.sample_rate.to_le_bytes());
        payload.extend_from_slice(&self.clock_generation.to_le_bytes());
        payload.extend_from_slice(&self.audio_clock_sample.to_le_bytes());
        payload.extend_from_slice(&self.samples);
        payload
    }

    /// Decodes one block payload that includes its header.
    fn decode_payload(payload: &[u8]) -> Result<Self, OutputFrameError> {
        if payload.len() < OUTPUT_BLOCK_HEADER_BYTES {
            return Err(OutputFrameError::InvalidLength(payload.len()));
        }
        let samples = payload[OUTPUT_BLOCK_HEADER_BYTES..].to_vec();
        let sample_bytes = samples.len();
        Self::new(
            u32::from_le_bytes(payload[0..4].try_into().expect("u32 header slice")),
            u32::from_le_bytes(payload[4..8].try_into().expect("u32 header slice")),
            u64::from_le_bytes(payload[8..16].try_into().expect("u64 header slice")),
            samples,
        )
        .map_err(|_| OutputFrameError::InvalidSampleLength(sample_bytes))
    }
}

/// One decoded frame payload on a Host output stream.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OutputFramePayload {
    Keepalive,
    Replaced,
    Block(OutputBlock),
}

/// One frame yielded to callers of a Host output stream.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OutputFrame {
    Block(OutputBlock),
    Replaced,
}

/// Errors raised while decoding a Host output frame payload.
#[derive(Debug, thiserror::Error)]
pub enum OutputFrameError {
    #[error("host output frame has an invalid length: {0} bytes")]
    InvalidLength(usize),
    #[error("host output block has an invalid sample payload length: {0} bytes")]
    InvalidSampleLength(usize),
    #[error("host output stream ended with unknown reason {0}")]
    UnknownCloseReason(u8),
}

/// Decodes one output stream payload into its typed frame.
///
/// # Errors
///
/// Returns an error when a block header or sample payload is malformed or a
/// one-byte notice has an unknown reason.
pub fn decode_output_frame(payload: &[u8]) -> Result<OutputFramePayload, OutputFrameError> {
    match payload.len() {
        0 => Ok(OutputFramePayload::Keepalive),
        1 => match payload[0] {
            1 => Ok(OutputFramePayload::Replaced),
            reason => Err(OutputFrameError::UnknownCloseReason(reason)),
        },
        len if len < OUTPUT_BLOCK_HEADER_BYTES => Err(OutputFrameError::InvalidLength(len)),
        _ => Ok(OutputFramePayload::Block(OutputBlock::decode_payload(
            payload,
        )?)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_frames_round_trip_and_reject_malformed_payloads() {
        // Arrange
        let block = OutputBlock::new(48_000, 7, 1_234_567, vec![0x34, 0x12, 0xcc, 0xed]).unwrap();

        // Act
        let payload = block.encode_payload();
        let decoded = decode_output_frame(&payload).unwrap();

        // Assert
        assert_eq!(payload.len(), OUTPUT_BLOCK_HEADER_BYTES + 4);
        assert_eq!(decoded, OutputFramePayload::Block(block));
        assert_eq!(
            decode_output_frame(OUTPUT_KEEPALIVE_PAYLOAD).unwrap(),
            OutputFramePayload::Keepalive
        );
        assert_eq!(
            decode_output_frame(OUTPUT_REPLACED_PAYLOAD).unwrap(),
            OutputFramePayload::Replaced
        );
        assert!(matches!(
            decode_output_frame(&[2]),
            Err(OutputFrameError::UnknownCloseReason(2))
        ));
        assert!(matches!(
            decode_output_frame(&[0; 8]),
            Err(OutputFrameError::InvalidLength(8))
        ));
        assert!(matches!(
            decode_output_frame(&[0; OUTPUT_BLOCK_HEADER_BYTES + 3]),
            Err(OutputFrameError::InvalidSampleLength(3))
        ));
        assert!(matches!(
            OutputBlock::new(48_000, 7, 0, vec![0; 3]),
            Err(OutputFrameError::InvalidSampleLength(3))
        ));
    }
}
