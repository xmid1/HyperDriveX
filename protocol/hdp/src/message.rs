use std::fmt;
use std::ops::{BitOr, BitOrAssign};

use crate::error::ProtocolError;

/// Who is allowed to send a message type in HDP v1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Request,
    Response,
    Either,
}

/// HDP v1 message types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum MessageType {
    Hello = 0x01,
    HelloAck = 0x02,
    AuthChallenge = 0x03,
    AuthResponse = 0x04,
    SessionOpen = 0x05,
    SessionOpenAck = 0x06,
    DeviceInfo = 0x10,
    DeviceInfoResponse = 0x11,
    GetCapacity = 0x12,
    Capacity = 0x13,
    BlockRead = 0x20,
    BlockReadResponse = 0x21,
    BlockWrite = 0x22,
    BlockWriteResponse = 0x23,
    BlockDeallocate = 0x24,
    BlockDeallocateResponse = 0x25,
    Flush = 0x30,
    FlushResponse = 0x31,
    Heartbeat = 0x40,
    HeartbeatAck = 0x41,
    Error = 0x50,
    Cancel = 0x52,
    CancelAck = 0x53,
    SessionClose = 0x60,
    SessionCloseAck = 0x61,
    SessionReset = 0x62,
    SessionResetAck = 0x63,
    RecoveryQuery = 0x70,
    RecoveryStatus = 0x71,
    RecoveryComplete = 0x72,
    Disconnect = 0x7f,
}

impl MessageType {
    /// Decodes a wire message type.
    #[must_use]
    pub const fn from_u8(value: u8) -> Option<Self> {
        Some(match value {
            0x01 => Self::Hello,
            0x02 => Self::HelloAck,
            0x03 => Self::AuthChallenge,
            0x04 => Self::AuthResponse,
            0x05 => Self::SessionOpen,
            0x06 => Self::SessionOpenAck,
            0x10 => Self::DeviceInfo,
            0x11 => Self::DeviceInfoResponse,
            0x12 => Self::GetCapacity,
            0x13 => Self::Capacity,
            0x20 => Self::BlockRead,
            0x21 => Self::BlockReadResponse,
            0x22 => Self::BlockWrite,
            0x23 => Self::BlockWriteResponse,
            0x24 => Self::BlockDeallocate,
            0x25 => Self::BlockDeallocateResponse,
            0x30 => Self::Flush,
            0x31 => Self::FlushResponse,
            0x40 => Self::Heartbeat,
            0x41 => Self::HeartbeatAck,
            0x50 => Self::Error,
            0x52 => Self::Cancel,
            0x53 => Self::CancelAck,
            0x60 => Self::SessionClose,
            0x61 => Self::SessionCloseAck,
            0x62 => Self::SessionReset,
            0x63 => Self::SessionResetAck,
            0x70 => Self::RecoveryQuery,
            0x71 => Self::RecoveryStatus,
            0x72 => Self::RecoveryComplete,
            0x7f => Self::Disconnect,
            _ => return None,
        })
    }

    /// Returns the numeric wire value.
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Stable name used in logs and diagnostics.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Hello => "HELLO",
            Self::HelloAck => "HELLO_ACK",
            Self::AuthChallenge => "AUTH_CHALLENGE",
            Self::AuthResponse => "AUTH_RESPONSE",
            Self::SessionOpen => "SESSION_OPEN",
            Self::SessionOpenAck => "SESSION_OPEN_ACK",
            Self::DeviceInfo => "DEVICE_INFO",
            Self::DeviceInfoResponse => "DEVICE_INFO_RESPONSE",
            Self::GetCapacity => "GET_CAPACITY",
            Self::Capacity => "CAPACITY",
            Self::BlockRead => "BLOCK_READ",
            Self::BlockReadResponse => "BLOCK_READ_RESPONSE",
            Self::BlockWrite => "BLOCK_WRITE",
            Self::BlockWriteResponse => "BLOCK_WRITE_RESPONSE",
            Self::BlockDeallocate => "BLOCK_DEALLOCATE",
            Self::BlockDeallocateResponse => "BLOCK_DEALLOCATE_RESPONSE",
            Self::Flush => "FLUSH",
            Self::FlushResponse => "FLUSH_RESPONSE",
            Self::Heartbeat => "HEARTBEAT",
            Self::HeartbeatAck => "HEARTBEAT_ACK",
            Self::Error => "ERROR",
            Self::Cancel => "CANCEL",
            Self::CancelAck => "CANCEL_ACK",
            Self::SessionClose => "SESSION_CLOSE",
            Self::SessionCloseAck => "SESSION_CLOSE_ACK",
            Self::SessionReset => "SESSION_RESET",
            Self::SessionResetAck => "SESSION_RESET_ACK",
            Self::RecoveryQuery => "RECOVERY_QUERY",
            Self::RecoveryStatus => "RECOVERY_STATUS",
            Self::RecoveryComplete => "RECOVERY_COMPLETE",
            Self::Disconnect => "DISCONNECT",
        }
    }

    /// The direction required for this message type.
    #[must_use]
    pub const fn direction(self) -> Direction {
        match self {
            Self::Error | Self::Disconnect => Direction::Either,
            Self::Hello
            | Self::AuthResponse
            | Self::SessionOpen
            | Self::DeviceInfo
            | Self::GetCapacity
            | Self::BlockRead
            | Self::BlockWrite
            | Self::BlockDeallocate
            | Self::Flush
            | Self::Heartbeat
            | Self::Cancel
            | Self::SessionClose
            | Self::SessionReset
            | Self::RecoveryQuery => Direction::Request,
            Self::HelloAck
            | Self::AuthChallenge
            | Self::SessionOpenAck
            | Self::DeviceInfoResponse
            | Self::Capacity
            | Self::BlockReadResponse
            | Self::BlockWriteResponse
            | Self::BlockDeallocateResponse
            | Self::FlushResponse
            | Self::HeartbeatAck
            | Self::CancelAck
            | Self::SessionCloseAck
            | Self::SessionResetAck
            | Self::RecoveryStatus
            | Self::RecoveryComplete => Direction::Response,
        }
    }
}

impl fmt::Display for MessageType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl TryFrom<u8> for MessageType {
    type Error = ProtocolError;

    fn try_from(value: u8) -> Result<Self, ProtocolError> {
        Self::from_u8(value).ok_or(ProtocolError::UnknownMessageType(value))
    }
}

/// HDP v1 frame flags.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flags(u16);

impl Flags {
    pub const NONE: Self = Self(0);
    pub const REQUEST: Self = Self(0x0001);
    pub const RESPONSE: Self = Self(0x0002);
    pub const RETRANSMIT: Self = Self(0x0004);
    pub const URGENT: Self = Self(0x0008);
    pub const PARTIAL: Self = Self(0x0010);

    const ALLOWED: u16 =
        Self::REQUEST.0 | Self::RESPONSE.0 | Self::RETRANSMIT.0 | Self::URGENT.0 | Self::PARTIAL.0;

    /// Creates flags from raw bits, rejecting unknown bits.
    #[must_use]
    pub const fn from_bits(bits: u16) -> Option<Self> {
        if bits & !Self::ALLOWED != 0 {
            None
        } else {
            Some(Self(bits))
        }
    }

    /// Returns the raw bit representation.
    #[must_use]
    pub const fn bits(self) -> u16 {
        self.0
    }

    /// Returns true when every bit in `other` is set.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// Returns true when this is a request frame.
    #[must_use]
    pub const fn is_request(self) -> bool {
        self.0 & Self::REQUEST.0 != 0
    }

    /// Returns true when this is a response frame.
    #[must_use]
    pub const fn is_response(self) -> bool {
        self.0 & Self::RESPONSE.0 != 0
    }

    /// Validates direction, type coupling, and reserved flag semantics.
    pub fn validate_for(self, direction: Direction) -> Result<(), ProtocolError> {
        let request = self.is_request();
        let response = self.is_response();

        if request == response {
            return Err(ProtocolError::InvalidFlags(
                "exactly one of REQUEST or RESPONSE must be set",
            ));
        }
        if self.contains(Self::RETRANSMIT) && !request {
            return Err(ProtocolError::InvalidFlags(
                "RETRANSMIT is only valid on requests",
            ));
        }
        if self.contains(Self::URGENT) && !request {
            return Err(ProtocolError::InvalidFlags(
                "URGENT is only valid on requests",
            ));
        }

        match direction {
            Direction::Request if !request => Err(ProtocolError::InvalidDirection),
            Direction::Response if !response => Err(ProtocolError::InvalidDirection),
            Direction::Request | Direction::Response | Direction::Either => Ok(()),
        }
    }
}

impl BitOr for Flags {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for Flags {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}
