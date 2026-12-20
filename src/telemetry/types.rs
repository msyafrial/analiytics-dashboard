use serde::{Deserialize, Serialize};
use std::fmt;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum DomainError {
    #[error("invalid topic prefix")]
    InvalidPrefix,
    #[error("invalid gateway id")]
    InvalidGatewayId,
    #[error("invalid mac address")]
    InvalidMac,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TopicPrefix(compact_str::CompactString);

impl TopicPrefix {
    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        let normalized = raw.trim().to_ascii_lowercase();
        let valid_len = (1..=24).contains(&normalized.len());
        let valid_chars = normalized
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
        if !valid_len || !valid_chars {
            return Err(DomainError::InvalidPrefix);
        }
        Ok(Self(compact_str::CompactString::from(normalized)))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for TopicPrefix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct GatewayId(compact_str::CompactString);

impl GatewayId {
    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        let normalized = raw.trim().to_ascii_lowercase();
        let valid_len = (1..=32).contains(&normalized.len());
        let valid_chars = normalized
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-');
        if !valid_len || !valid_chars {
            return Err(DomainError::InvalidGatewayId);
        }
        Ok(Self(compact_str::CompactString::from(normalized)))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for GatewayId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct GatewayKey {
    pub prefix: TopicPrefix,
    pub device_id: GatewayId,
}

impl GatewayKey {
    pub fn new(prefix: TopicPrefix, device_id: GatewayId) -> Self {
        Self { prefix, device_id }
    }

    pub fn composite(&self) -> compact_str::CompactString {
        compact_str::format_compact!("{}/{}", self.prefix.as_str(), self.device_id.as_str())
    }
}

impl fmt::Display for GatewayKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.prefix.as_str(), self.device_id.as_str())
    }
}

pub fn scope_matches(scope: &[GatewayKey], key: &GatewayKey) -> bool {
    scope.is_empty() || scope.contains(key)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MacAddress(pub [u8; 6]);

impl MacAddress {
    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        let cleaned = raw.trim();
        let mut bytes = [0u8; 6];
        let mut count = 0usize;
        for part in cleaned.split(':') {
            if count >= 6 || part.len() != 2 {
                return Err(DomainError::InvalidMac);
            }
            bytes[count] = u8::from_str_radix(part, 16).map_err(|_| DomainError::InvalidMac)?;
            count += 1;
        }
        if count != 6 {
            return Err(DomainError::InvalidMac);
        }
        Ok(Self(bytes))
    }

    pub fn to_compact(&self) -> compact_str::CompactString {
        let b = &self.0;
        compact_str::format_compact!(
            "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
            b[0],
            b[1],
            b[2],
            b[3],
            b[4],
            b[5]
        )
    }
}

impl fmt::Display for MacAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let b = &self.0;
        write!(
            f,
            "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
            b[0], b[1], b[2], b[3], b[4], b[5]
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RssiDbm(pub i8);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct EpochSec(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProtocolKind {
    MokoAlarm,
    MokoSensor,
    MokoDevice,
    MokoAcc,
    MokoTh,
    MokoIbeacon,
    Ibeacon,
    EddyUid,
    EddyUrl,
    EddyTlm,
    MinewExt,
    MinewInfo,
    MinewHt,
    MinewTemp,
    MinewAcc,
    MinewLux,
    MinewPressure,
    MinewPir,
    MinewTvoc,
    MinewDfu,
    MinewDeviceInfo,
    MinewConfig,
    MinewAccGyro,
    MinewDigitalPressure,
    MinewMagnetometer,
    MinewVibration,
    MinewPhotoresistance,
    MinewTamper,
    Raw,
}

impl ProtocolKind {
    pub const fn code(self) -> &'static str {
        match self {
            Self::MokoAlarm => "moko_alarm",
            Self::MokoSensor => "moko_sensor",
            Self::MokoDevice => "moko_device",
            Self::MokoAcc => "moko_acc",
            Self::MokoTh => "moko_th",
            Self::MokoIbeacon => "moko_ibeacon",
            Self::Ibeacon => "ibeacon",
            Self::EddyUid => "eddy_uid",
            Self::EddyUrl => "eddy_url",
            Self::EddyTlm => "eddy_tlm",
            Self::MinewExt => "minew_ext",
            Self::MinewInfo => "minew_info",
            Self::MinewHt => "minew_ht",
            Self::MinewTemp => "minew_temp",
            Self::MinewAcc => "minew_acc",
            Self::MinewLux => "minew_lux",
            Self::MinewPressure => "minew_pressure",
            Self::MinewPir => "minew_pir",
            Self::MinewTvoc => "minew_tvoc",
            Self::MinewDfu => "minew_dfu",
            Self::MinewDeviceInfo => "minew_device_info",
            Self::MinewConfig => "minew_config",
            Self::MinewAccGyro => "minew_acc_gyro",
            Self::MinewDigitalPressure => "minew_digital_pressure",
            Self::MinewMagnetometer => "minew_magnetometer",
            Self::MinewVibration => "minew_vibration",
            Self::MinewPhotoresistance => "minew_photoresistance",
            Self::MinewTamper => "minew_tamper",
            Self::Raw => "raw",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::MokoAlarm => "MOKO BXP Alarm",
            Self::MokoSensor => "MOKO BXP Sensor Info",
            Self::MokoDevice => "MOKO Device Info",
            Self::MokoAcc => "MOKO 3-Axis Acc",
            Self::MokoTh => "MOKO Temp & Humidity",
            Self::MokoIbeacon => "MOKO iBeacon Info",
            Self::Ibeacon => "iBeacon",
            Self::EddyUid => "Eddystone-UID",
            Self::EddyUrl => "Eddystone-URL",
            Self::EddyTlm => "Eddystone-TLM",
            Self::MinewExt => "Minew iBeacon_ext",
            Self::MinewInfo | Self::MinewDeviceInfo => "Minew Device Info",
            Self::MinewHt => "Minew HT",
            Self::MinewTemp => "Minew Temp",
            Self::MinewAcc => "Minew ACC-Axis",
            Self::MinewLux => "Minew Light Lux",
            Self::MinewPressure => "Minew Pressure",
            Self::MinewPir => "Minew PIR",
            Self::MinewTvoc => "Minew TVOC",
            Self::MinewDfu => "Minew DFU",
            Self::MinewConfig => "Minew Config",
            Self::MinewAccGyro => "Minew Acc & Gyro",
            Self::MinewDigitalPressure => "Minew Digital Pressure",
            Self::MinewMagnetometer => "Minew Magnetometer",
            Self::MinewVibration => "Minew Vibration",
            Self::MinewPhotoresistance => "Minew Photoresistance",
            Self::MinewTamper => "Minew Tamper Proof",
            Self::Raw => "Raw BLE Data",
        }
    }

    pub const fn vendor_class(self) -> &'static str {
        match self {
            Self::MokoAlarm
            | Self::MokoSensor
            | Self::MokoDevice
            | Self::MokoAcc
            | Self::MokoTh
            | Self::MokoIbeacon => "moko",
            Self::Ibeacon => "apple",
            Self::EddyUid | Self::EddyUrl | Self::EddyTlm => "eddy",
            Self::MinewExt
            | Self::MinewInfo
            | Self::MinewHt
            | Self::MinewTemp
            | Self::MinewAcc
            | Self::MinewLux
            | Self::MinewPressure
            | Self::MinewPir
            | Self::MinewTvoc
            | Self::MinewDfu
            | Self::MinewDeviceInfo
            | Self::MinewConfig
            | Self::MinewAccGyro
            | Self::MinewDigitalPressure
            | Self::MinewMagnetometer
            | Self::MinewVibration
            | Self::MinewPhotoresistance
            | Self::MinewTamper => "minew",
            Self::Raw => "raw",
        }
    }

    pub const fn mix_bucket(self) -> usize {
        match self {
            Self::Ibeacon => 0,
            Self::EddyUid | Self::EddyUrl | Self::EddyTlm => 1,
            Self::MokoAlarm
            | Self::MokoSensor
            | Self::MokoDevice
            | Self::MokoAcc
            | Self::MokoTh
            | Self::MokoIbeacon => 2,
            Self::Raw => 4,
            _ => 3,
        }
    }

    pub const fn is_ibeacon(self) -> bool {
        matches!(self, Self::Ibeacon | Self::MinewExt | Self::MokoIbeacon)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum DropReason {
    TtlDrift = 0,
    RssiThreshold = 1,
    UuidMismatch = 2,
    MajorMinorMismatch = 3,
    RateBufferOverflow = 4,
    MalformedFrame = 5,
    UnknownProtocol = 6,
    TopicAnomaly = 7,
}

impl DropReason {
    pub const ALL: [Self; 8] = [
        Self::TtlDrift,
        Self::RssiThreshold,
        Self::UuidMismatch,
        Self::MajorMinorMismatch,
        Self::RateBufferOverflow,
        Self::MalformedFrame,
        Self::UnknownProtocol,
        Self::TopicAnomaly,
    ];

    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::TtlDrift),
            1 => Some(Self::RssiThreshold),
            2 => Some(Self::UuidMismatch),
            3 => Some(Self::MajorMinorMismatch),
            4 => Some(Self::RateBufferOverflow),
            5 => Some(Self::MalformedFrame),
            6 => Some(Self::UnknownProtocol),
            7 => Some(Self::TopicAnomaly),
            _ => None,
        }
    }

    pub const fn code(self) -> u8 {
        self as u8
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::TtlDrift => "TTL / Clock Drift",
            Self::RssiThreshold => "RSSI Threshold",
            Self::UuidMismatch => "UUID Filter",
            Self::MajorMinorMismatch => "Major / Minor",
            Self::RateBufferOverflow => "Rate / Queue Cap",
            Self::MalformedFrame => "Malformed 44B / AD",
            Self::UnknownProtocol => "Unknown Protocol",
            Self::TopicAnomaly => "Topic / Gateway",
        }
    }
}
