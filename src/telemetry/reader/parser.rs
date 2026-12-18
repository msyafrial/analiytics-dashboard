use compact_str::CompactString;
use thiserror::Error;

pub const MIN_READER_FRAME_BYTES: usize = 34;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ReaderDecodeError {
    #[error("payload length {0} is shorter than 34 bytes")]
    PayloadTooShort(usize),
    #[error("invalid or empty ASCII readerCode in bytes 24..30")]
    InvalidReaderCode,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReaderBeaconFrame {
    pub reader_code: CompactString,
    pub major: u16,
    pub minor: u16,
    pub rssi: i8,
}

impl ReaderBeaconFrame {
    pub fn parse(payload: &[u8]) -> Result<Self, ReaderDecodeError> {
        if payload.len() < MIN_READER_FRAME_BYTES {
            return Err(ReaderDecodeError::PayloadTooShort(payload.len()));
        }
        let reader_code =
            sanitize_reader_code(&payload[24..30]).ok_or(ReaderDecodeError::InvalidReaderCode)?;
        let major = u16::from_be_bytes([payload[16], payload[17]]);
        let minor = u16::from_be_bytes([payload[18], payload[19]]);
        let rssi = payload[20] as i8;

        Ok(Self {
            reader_code,
            major,
            minor,
            rssi,
        })
    }
}

pub fn parse_reader_hb_code(payload: &[u8]) -> Result<CompactString, ReaderDecodeError> {
    sanitize_reader_code(payload).ok_or(ReaderDecodeError::InvalidReaderCode)
}

pub fn peek_reader_code(payload: &[u8]) -> Option<CompactString> {
    if payload.len() < 30 {
        return None;
    }
    sanitize_reader_code(&payload[24..30])
}

fn sanitize_reader_code(raw: &[u8]) -> Option<CompactString> {
    let mut end = raw.len();
    while end > 0 && (raw[end - 1] == 0 || raw[end - 1].is_ascii_whitespace()) {
        end -= 1;
    }
    let mut start = 0usize;
    while start < end && (raw[start] == 0 || raw[start].is_ascii_whitespace()) {
        start += 1;
    }
    let trimmed = &raw[start..end];
    if trimmed.is_empty() || trimmed.len() > 24 {
        return None;
    }
    if !trimmed
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
    {
        return None;
    }
    let text = std::str::from_utf8(trimmed).ok()?;
    Some(CompactString::from(text.to_ascii_lowercase()))
}
