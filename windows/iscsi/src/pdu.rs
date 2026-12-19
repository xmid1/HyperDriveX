//! iSCSI PDU layout, framing, digests, and builders (RFC 7143 section 11).

use std::fmt;
use std::io::{self, Read};

use crate::crc32c::digest_bytes;

/// Fixed Basic Header Segment length in bytes.
pub const BHS_LEN: usize = 48;
/// Reserved tag value (`0xffffffff`).
pub const RESERVED_TAG: u32 = 0xFFFF_FFFF;
/// Largest data segment length representable in the 24-bit BHS field.
pub const MAX_DATA_SEGMENT: usize = 0x00FF_FFFF;

/// Initiator opcodes (bits 5..0 of BHS byte 0).
pub const OP_NOP_OUT: u8 = 0x00;
pub const OP_SCSI_COMMAND: u8 = 0x01;
pub const OP_TMF_REQUEST: u8 = 0x02;
pub const OP_LOGIN_REQUEST: u8 = 0x03;
pub const OP_TEXT_REQUEST: u8 = 0x04;
pub const OP_SCSI_DATA_OUT: u8 = 0x05;
pub const OP_LOGOUT_REQUEST: u8 = 0x06;
pub const OP_SNACK: u8 = 0x10;

/// Target opcodes.
pub const OP_NOP_IN: u8 = 0x20;
pub const OP_SCSI_RESPONSE: u8 = 0x21;
pub const OP_TMF_RESPONSE: u8 = 0x22;
pub const OP_LOGIN_RESPONSE: u8 = 0x23;
pub const OP_TEXT_RESPONSE: u8 = 0x24;
pub const OP_SCSI_DATA_IN: u8 = 0x25;
pub const OP_LOGOUT_RESPONSE: u8 = 0x26;
pub const OP_R2T: u8 = 0x31;
pub const OP_ASYNC_MESSAGE: u8 = 0x32;
pub const OP_REJECT: u8 = 0x3F;

/// Immediate bit in BHS byte 0.
pub const BHS_IMMEDIATE: u8 = 0x40;
/// Final bit shared by Text and SCSI Data PDUs.
pub const FLAG_FINAL: u8 = 0x80;
/// Continue bit shared by Text and Login PDUs.
pub const FLAG_CONTINUE: u8 = 0x40;
/// Transit bit in Login PDUs.
pub const FLAG_TRANSIT: u8 = 0x80;

/// SCSI Command byte 1 flags.
pub const CMD_F: u8 = 0x80;
pub const CMD_R: u8 = 0x40;
pub const CMD_W: u8 = 0x20;
pub const CMD_ATTR_MASK: u8 = 0x07;

/// SCSI Data-In byte 1 flags.
pub const DATA_IN_F: u8 = 0x80;
pub const DATA_IN_A: u8 = 0x40;
pub const DATA_IN_OVERFLOW: u8 = 0x04;
pub const DATA_IN_UNDERFLOW: u8 = 0x02;
pub const DATA_IN_STATUS: u8 = 0x01;

/// SCSI Data-Out byte 1 flag.
pub const DATA_OUT_F: u8 = 0x80;

/// SCSI Response byte 1 residual flags (fixed bit 7 = 1 always set by builder).
pub const SCSI_RESPONSE_OVERFLOW: u8 = 0x04;
pub const SCSI_RESPONSE_UNDERFLOW: u8 = 0x02;

/// Reject reason codes (RFC 7143 section 11.17.1).
pub const REJECT_DATA_DIGEST_ERROR: u8 = 0x02;
pub const REJECT_SNACK_REJECT: u8 = 0x03;
pub const REJECT_PROTOCOL_ERROR: u8 = 0x04;
pub const REJECT_COMMAND_NOT_SUPPORTED: u8 = 0x05;
pub const REJECT_TOO_MANY_IMMEDIATE: u8 = 0x06;
pub const REJECT_TASK_IN_PROGRESS: u8 = 0x07;
pub const REJECT_INVALID_DATA_ACK: u8 = 0x08;
pub const REJECT_INVALID_PDU_FIELD: u8 = 0x09;
pub const REJECT_LONG_OP: u8 = 0x0A;
pub const REJECT_WAITING_FOR_LOGOUT: u8 = 0x0C;

/// Task management function codes.
pub const TMF_ABORT_TASK: u8 = 1;
pub const TMF_ABORT_TASK_SET: u8 = 2;
pub const TMF_CLEAR_ACA: u8 = 3;
pub const TMF_CLEAR_TASK_SET: u8 = 4;
pub const TMF_LOGICAL_UNIT_RESET: u8 = 5;
pub const TMF_TARGET_WARM_RESET: u8 = 6;
pub const TMF_TARGET_COLD_RESET: u8 = 7;
pub const TMF_TASK_REASSIGN: u8 = 8;

/// Task management function response codes.
pub const TMF_RESP_COMPLETE: u8 = 0;
pub const TMF_RESP_TASK_NOT_FOUND: u8 = 1;
pub const TMF_RESP_LUN_NOT_FOUND: u8 = 2;
pub const TMF_RESP_NOT_SUPPORTED: u8 = 5;
pub const TMF_RESP_REJECTED: u8 = 255;

/// Logout reason codes and response codes.
pub const LOGOUT_CLOSE_SESSION: u8 = 0;
pub const LOGOUT_CLOSE_CONNECTION: u8 = 1;
pub const LOGOUT_REMOVE_FOR_RECOVERY: u8 = 2;
pub const LOGOUT_RESP_SUCCESS: u8 = 0;
pub const LOGOUT_RESP_CID_NOT_FOUND: u8 = 1;
pub const LOGOUT_RESP_RECOVERY_NOT_SUPPORTED: u8 = 2;
pub const LOGOUT_RESP_CLEANUP_FAILED: u8 = 3;

/// SCSI status values used by the target.
pub const SCSI_STATUS_GOOD: u8 = 0x00;
pub const SCSI_STATUS_CHECK_CONDITION: u8 = 0x02;
pub const SCSI_STATUS_BUSY: u8 = 0x08;

/// Session stage codes used in Login PDUs.
pub const STAGE_SECURITY: u8 = 0;
pub const STAGE_OPERATIONAL: u8 = 1;
pub const STAGE_FULL_FEATURE: u8 = 3;

/// A decoded or constructed iSCSI PDU: a 48-byte BHS plus unpadded data bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pdu {
    pub bhs: [u8; BHS_LEN],
    pub data: Vec<u8>,
}

impl Pdu {
    /// Creates a PDU from a BHS and data segment.
    #[must_use]
    pub fn new(bhs: [u8; BHS_LEN], data: Vec<u8>) -> Self {
        Self { bhs, data }
    }

    /// Returns the 6-bit opcode field.
    #[must_use]
    pub fn opcode(&self) -> u8 {
        self.bhs[0] & 0x3F
    }

    /// Returns whether the Immediate bit is set in byte 0.
    #[must_use]
    pub fn immediate(&self) -> bool {
        self.bhs[0] & BHS_IMMEDIATE != 0
    }

    /// Returns BHS byte 1 (opcode-specific flags).
    #[must_use]
    pub fn flags(&self) -> u8 {
        self.bhs[1]
    }

    /// Returns the TotalAHSLength field in 4-byte words.
    #[must_use]
    pub fn ahs_length(&self) -> usize {
        usize::from(self.bhs[4]) * 4
    }

    /// Returns the 24-bit DataSegmentLength field.
    #[must_use]
    pub fn data_segment_length(&self) -> usize {
        get_u24(&self.bhs, 5)
    }

    /// Serializes the PDU, setting DataSegmentLength and adding negotiated
    /// digests. Padding bytes are zeroed.
    #[must_use]
    pub fn encode(&self, header_digest: bool, data_digest: bool) -> Vec<u8> {
        let data_len = self.data.len().min(MAX_DATA_SEGMENT);
        let padded_len = (data_len + 3) & !3;
        let mut bhs = self.bhs;
        set_u24(&mut bhs, 5, data_len);
        let mut out = Vec::with_capacity(
            BHS_LEN
                + usize::from(header_digest) * 4
                + padded_len
                + usize::from(data_digest && data_len > 0) * 4,
        );
        out.extend_from_slice(&bhs);
        if header_digest {
            out.extend_from_slice(&digest_bytes(&bhs));
        }
        if data_len > 0 {
            out.extend_from_slice(&self.data[..data_len]);
            out.resize(out.len() + (padded_len - data_len), 0);
            if data_digest {
                out.extend_from_slice(&digest_bytes(
                    &out[BHS_LEN + usize::from(header_digest) * 4..],
                ));
            }
        }
        out
    }

    /// Writes the encoded PDU to `writer`.
    pub fn write_to<W: io::Write>(
        &self,
        writer: &mut W,
        header_digest: bool,
        data_digest: bool,
    ) -> io::Result<()> {
        writer.write_all(&self.encode(header_digest, data_digest))
    }
}

/// Errors returned while reading a PDU from the transport.
#[derive(Debug)]
pub enum PduReadError {
    Io(io::Error),
    HeaderDigestMismatch,
    DataDigestMismatch { bhs: [u8; BHS_LEN] },
    DataSegmentTooLarge { length: usize, limit: usize },
}

impl fmt::Display for PduReadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "iSCSI transport read failed: {error}"),
            Self::HeaderDigestMismatch => formatter.write_str("iSCSI header digest mismatch"),
            Self::DataDigestMismatch { .. } => formatter.write_str("iSCSI data digest mismatch"),
            Self::DataSegmentTooLarge { length, limit } => write!(
                formatter,
                "iSCSI data segment length {length} exceeds limit {limit}"
            ),
        }
    }
}

impl std::error::Error for PduReadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for PduReadError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Reads one PDU, validating and stripping header/data digests.
///
/// `max_data_len` bounds the attacker-controlled 24-bit DataSegmentLength.
/// The returned PDU contains the unpadded data segment.
pub fn read_pdu<R: Read>(
    reader: &mut R,
    header_digest: bool,
    data_digest: bool,
    max_data_len: usize,
) -> Result<Pdu, PduReadError> {
    let mut bhs = [0_u8; BHS_LEN];
    reader.read_exact(&mut bhs)?;
    let ahs_len = usize::from(bhs[4]) * 4;
    let mut header = Vec::with_capacity(BHS_LEN + ahs_len + if header_digest { 4 } else { 0 });
    header.extend_from_slice(&bhs);
    if ahs_len > 0 {
        let start = header.len();
        header.resize(start + ahs_len, 0);
        reader.read_exact(&mut header[start..])?;
    }
    if header_digest {
        let mut digest = [0_u8; 4];
        reader.read_exact(&mut digest)?;
        if digest != digest_bytes(&header) {
            return Err(PduReadError::HeaderDigestMismatch);
        }
    }
    let data_len = get_u24(&bhs, 5);
    if data_len > max_data_len {
        return Err(PduReadError::DataSegmentTooLarge {
            length: data_len,
            limit: max_data_len,
        });
    }
    let padded_len = (data_len + 3) & !3;
    let mut data = Vec::new();
    if padded_len > 0 {
        data.resize(padded_len, 0);
        reader.read_exact(&mut data)?;
        if data_digest && data_len > 0 {
            let mut digest = [0_u8; 4];
            reader.read_exact(&mut digest)?;
            if digest != digest_bytes(&data) {
                return Err(PduReadError::DataDigestMismatch { bhs });
            }
        }
        data.truncate(data_len);
    }
    Ok(Pdu::new(bhs, data))
}

/// Reads a big-endian `u16` from `bytes[offset..offset+2]`.
#[must_use]
pub fn get_u16(bytes: &[u8], offset: usize) -> u16 {
    match bytes.get(offset..offset + 2) {
        Some(slice) => u16::from_be_bytes([slice[0], slice[1]]),
        None => 0,
    }
}

/// Reads a big-endian 24-bit integer from `bytes[offset..offset+3]`.
#[must_use]
pub fn get_u24(bytes: &[u8], offset: usize) -> usize {
    match bytes.get(offset..offset + 3) {
        Some(slice) => {
            (usize::from(slice[0]) << 16) | (usize::from(slice[1]) << 8) | usize::from(slice[2])
        }
        None => 0,
    }
}

/// Reads a big-endian `u32` from `bytes[offset..offset+4]`.
#[must_use]
pub fn get_u32(bytes: &[u8], offset: usize) -> u32 {
    match bytes.get(offset..offset + 4) {
        Some(slice) => u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]),
        None => 0,
    }
}

/// Reads a big-endian `u64` from `bytes[offset..offset+8]`.
#[must_use]
pub fn get_u64(bytes: &[u8], offset: usize) -> u64 {
    match bytes.get(offset..offset + 8) {
        Some(slice) => u64::from_be_bytes([
            slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
        ]),
        None => 0,
    }
}

/// Writes a big-endian `u16` at `bytes[offset..offset+2]`.
pub fn put_u16(bytes: &mut [u8], offset: usize, value: u16) {
    if let Some(slice) = bytes.get_mut(offset..offset + 2) {
        slice.copy_from_slice(&value.to_be_bytes());
    }
}

/// Writes a big-endian 24-bit integer at `bytes[offset..offset+3]`.
pub fn set_u24(bytes: &mut [u8], offset: usize, value: usize) {
    if let Some(slice) = bytes.get_mut(offset..offset + 3) {
        slice[0] = ((value >> 16) & 0xFF) as u8;
        slice[1] = ((value >> 8) & 0xFF) as u8;
        slice[2] = (value & 0xFF) as u8;
    }
}

/// Writes a big-endian `u32` at `bytes[offset..offset+4]`.
pub fn put_u32(bytes: &mut [u8], offset: usize, value: u32) {
    if let Some(slice) = bytes.get_mut(offset..offset + 4) {
        slice.copy_from_slice(&value.to_be_bytes());
    }
}

/// Writes a big-endian `u64` at `bytes[offset..offset+8]`.
pub fn put_u64(bytes: &mut [u8], offset: usize, value: u64) {
    if let Some(slice) = bytes.get_mut(offset..offset + 8) {
        slice.copy_from_slice(&value.to_be_bytes());
    }
}

fn base_bhs(opcode: u8, byte1: u8) -> [u8; BHS_LEN] {
    let mut bhs = [0_u8; BHS_LEN];
    bhs[0] = opcode;
    bhs[1] = byte1;
    bhs
}

/// NOP-Out request builder (used by tests and initiator helpers).
#[must_use]
pub fn nop_out(
    itt: u32,
    ttt: u32,
    cmd_sn: u32,
    exp_stat_sn: u32,
    lun: u64,
    immediate: bool,
    data: &[u8],
) -> Pdu {
    let mut bhs = base_bhs(OP_NOP_OUT | if immediate { BHS_IMMEDIATE } else { 0 }, 0x80);
    put_u64(&mut bhs, 8, lun);
    put_u32(&mut bhs, 16, itt);
    put_u32(&mut bhs, 20, ttt);
    put_u32(&mut bhs, 24, cmd_sn);
    put_u32(&mut bhs, 28, exp_stat_sn);
    Pdu::new(bhs, data.to_vec())
}

/// NOP-In response builder.
#[must_use]
pub fn nop_in(
    itt: u32,
    ttt: u32,
    lun: u64,
    stat_sn: u32,
    exp_cmd_sn: u32,
    max_cmd_sn: u32,
    data: &[u8],
) -> Pdu {
    let mut bhs = base_bhs(OP_NOP_IN, 0x80);
    put_u64(&mut bhs, 8, lun);
    put_u32(&mut bhs, 16, itt);
    put_u32(&mut bhs, 20, ttt);
    put_u32(&mut bhs, 24, stat_sn);
    put_u32(&mut bhs, 28, exp_cmd_sn);
    put_u32(&mut bhs, 32, max_cmd_sn);
    Pdu::new(bhs, data.to_vec())
}

/// SCSI Command request builder.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn scsi_command(
    itt: u32,
    lun: u64,
    edtl: u32,
    cmd_sn: u32,
    exp_stat_sn: u32,
    cdb: &[u8],
    byte1: u8,
    immediate: bool,
    data: &[u8],
) -> Pdu {
    let mut bhs = base_bhs(
        OP_SCSI_COMMAND | if immediate { BHS_IMMEDIATE } else { 0 },
        byte1,
    );
    put_u64(&mut bhs, 8, lun);
    put_u32(&mut bhs, 16, itt);
    put_u32(&mut bhs, 20, edtl);
    put_u32(&mut bhs, 24, cmd_sn);
    put_u32(&mut bhs, 28, exp_stat_sn);
    let copy_len = cdb.len().min(16);
    bhs[32..32 + copy_len].copy_from_slice(&cdb[..copy_len]);
    Pdu::new(bhs, data.to_vec())
}

/// SCSI Response builder. `sense` is wrapped with its 2-byte length prefix.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn scsi_response(
    itt: u32,
    stat_sn: u32,
    exp_cmd_sn: u32,
    max_cmd_sn: u32,
    response: u8,
    status: u8,
    residual_flags: u8,
    residual_count: u32,
    exp_data_sn: u32,
    sense: Option<&[u8]>,
) -> Pdu {
    let mut bhs = base_bhs(OP_SCSI_RESPONSE, 0x80 | (residual_flags & 0x1E));
    bhs[2] = response;
    bhs[3] = status;
    put_u32(&mut bhs, 16, itt);
    put_u32(&mut bhs, 24, stat_sn);
    put_u32(&mut bhs, 28, exp_cmd_sn);
    put_u32(&mut bhs, 32, max_cmd_sn);
    put_u32(&mut bhs, 36, exp_data_sn);
    put_u32(&mut bhs, 44, residual_count);
    let data = match sense {
        Some(sense) => {
            let mut segment = Vec::with_capacity(2 + sense.len());
            segment.extend_from_slice(&(sense.len() as u16).to_be_bytes());
            segment.extend_from_slice(sense);
            segment
        }
        None => Vec::new(),
    };
    Pdu::new(bhs, data)
}

/// Parameters for a SCSI Data-In PDU.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DataInHeader {
    pub itt: u32,
    pub ttt: u32,
    pub stat_sn: u32,
    pub exp_cmd_sn: u32,
    pub max_cmd_sn: u32,
    pub data_sn: u32,
    pub buffer_offset: u32,
    pub residual_flags: u8,
    pub residual_count: u32,
    pub status: u8,
    pub byte1: u8,
}

/// SCSI Data-In builder.
#[must_use]
pub fn scsi_data_in(header: DataInHeader, data: &[u8]) -> Pdu {
    let mut bhs = base_bhs(OP_SCSI_DATA_IN, header.byte1);
    put_u32(&mut bhs, 16, header.itt);
    put_u32(&mut bhs, 20, header.ttt);
    put_u32(&mut bhs, 24, header.stat_sn);
    put_u32(&mut bhs, 28, header.exp_cmd_sn);
    put_u32(&mut bhs, 32, header.max_cmd_sn);
    put_u32(&mut bhs, 36, header.data_sn);
    put_u32(&mut bhs, 40, header.buffer_offset);
    put_u32(&mut bhs, 44, header.residual_count);
    bhs[3] = header.status;
    Pdu::new(bhs, data.to_vec())
}

/// Ready To Transfer builder.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn r2t(
    itt: u32,
    ttt: u32,
    stat_sn: u32,
    exp_cmd_sn: u32,
    max_cmd_sn: u32,
    r2tsn: u32,
    buffer_offset: u32,
    desired_data_length: u32,
    lun: u64,
) -> Pdu {
    let mut bhs = base_bhs(OP_R2T, 0x80);
    put_u64(&mut bhs, 8, lun);
    put_u32(&mut bhs, 16, itt);
    put_u32(&mut bhs, 20, ttt);
    put_u32(&mut bhs, 24, stat_sn);
    put_u32(&mut bhs, 28, exp_cmd_sn);
    put_u32(&mut bhs, 32, max_cmd_sn);
    put_u32(&mut bhs, 36, r2tsn);
    put_u32(&mut bhs, 40, buffer_offset);
    put_u32(&mut bhs, 44, desired_data_length);
    Pdu::new(bhs, Vec::new())
}

/// SCSI Data-Out request builder.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn scsi_data_out(
    itt: u32,
    ttt: u32,
    exp_stat_sn: u32,
    data_sn: u32,
    buffer_offset: u32,
    lun: u64,
    f: bool,
    data: &[u8],
) -> Pdu {
    let mut bhs = base_bhs(OP_SCSI_DATA_OUT, if f { DATA_OUT_F } else { 0 });
    put_u64(&mut bhs, 8, lun);
    put_u32(&mut bhs, 16, itt);
    put_u32(&mut bhs, 20, ttt);
    put_u32(&mut bhs, 28, exp_stat_sn);
    put_u32(&mut bhs, 36, data_sn);
    put_u32(&mut bhs, 40, buffer_offset);
    Pdu::new(bhs, data.to_vec())
}

/// Text Request builder.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn text_request(
    itt: u32,
    ttt: u32,
    cmd_sn: u32,
    exp_stat_sn: u32,
    lun: u64,
    final_flag: bool,
    continue_flag: bool,
    immediate: bool,
    data: &[u8],
) -> Pdu {
    let mut byte1 = 0;
    if final_flag {
        byte1 |= FLAG_FINAL;
    }
    if continue_flag {
        byte1 |= FLAG_CONTINUE;
    }
    let mut bhs = base_bhs(
        OP_TEXT_REQUEST | if immediate { BHS_IMMEDIATE } else { 0 },
        byte1,
    );
    put_u64(&mut bhs, 8, lun);
    put_u32(&mut bhs, 16, itt);
    put_u32(&mut bhs, 20, ttt);
    put_u32(&mut bhs, 24, cmd_sn);
    put_u32(&mut bhs, 28, exp_stat_sn);
    Pdu::new(bhs, data.to_vec())
}

/// Text Response builder.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn text_response(
    itt: u32,
    ttt: u32,
    stat_sn: u32,
    exp_cmd_sn: u32,
    max_cmd_sn: u32,
    final_flag: bool,
    continue_flag: bool,
    data: &[u8],
) -> Pdu {
    let mut byte1 = 0;
    if final_flag {
        byte1 |= FLAG_FINAL;
    }
    if continue_flag {
        byte1 |= FLAG_CONTINUE;
    }
    let mut bhs = base_bhs(OP_TEXT_RESPONSE, byte1);
    put_u32(&mut bhs, 16, itt);
    put_u32(&mut bhs, 20, ttt);
    put_u32(&mut bhs, 24, stat_sn);
    put_u32(&mut bhs, 28, exp_cmd_sn);
    put_u32(&mut bhs, 32, max_cmd_sn);
    Pdu::new(bhs, data.to_vec())
}

/// Login Request builder.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn login_request(
    itt: u32,
    isid: [u8; 6],
    tsih: u16,
    cid: u16,
    cmd_sn: u32,
    exp_stat_sn: u32,
    version_max: u8,
    version_min: u8,
    csg: u8,
    nsg: u8,
    transit: bool,
    continue_flag: bool,
    data: &[u8],
) -> Pdu {
    let mut byte1 = ((csg & 0x03) << 2) | (nsg & 0x03);
    if transit {
        byte1 |= FLAG_TRANSIT;
    }
    if continue_flag {
        byte1 |= FLAG_CONTINUE;
    }
    let mut bhs = base_bhs(OP_LOGIN_REQUEST | BHS_IMMEDIATE, byte1);
    bhs[2] = version_max;
    bhs[3] = version_min;
    bhs[8..14].copy_from_slice(&isid);
    put_u16(&mut bhs, 14, tsih);
    put_u32(&mut bhs, 16, itt);
    put_u16(&mut bhs, 20, cid);
    put_u32(&mut bhs, 24, cmd_sn);
    put_u32(&mut bhs, 28, exp_stat_sn);
    Pdu::new(bhs, data.to_vec())
}

/// Parameters for a Login Response PDU.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoginResponseHeader {
    pub itt: u32,
    pub isid: [u8; 6],
    pub tsih: u16,
    pub stat_sn: u32,
    pub exp_cmd_sn: u32,
    pub max_cmd_sn: u32,
    pub version_max: u8,
    pub version_active: u8,
    pub csg: u8,
    pub nsg: u8,
    pub transit: bool,
    pub continue_flag: bool,
    pub status_class: u8,
    pub status_detail: u8,
}

/// Login Response builder.
#[must_use]
pub fn login_response(header: LoginResponseHeader, data: &[u8]) -> Pdu {
    let mut byte1 = ((header.csg & 0x03) << 2) | (header.nsg & 0x03);
    if header.transit {
        byte1 |= FLAG_TRANSIT;
    }
    if header.continue_flag {
        byte1 |= FLAG_CONTINUE;
    }
    let mut bhs = base_bhs(OP_LOGIN_RESPONSE, byte1);
    bhs[2] = header.version_max;
    bhs[3] = header.version_active;
    bhs[8..14].copy_from_slice(&header.isid);
    put_u16(&mut bhs, 14, header.tsih);
    put_u32(&mut bhs, 16, header.itt);
    put_u32(&mut bhs, 24, header.stat_sn);
    put_u32(&mut bhs, 28, header.exp_cmd_sn);
    put_u32(&mut bhs, 32, header.max_cmd_sn);
    bhs[36] = header.status_class;
    bhs[37] = header.status_detail;
    Pdu::new(bhs, data.to_vec())
}

/// Logout Request builder.
#[must_use]
pub fn logout_request(
    itt: u32,
    cid: u16,
    cmd_sn: u32,
    exp_stat_sn: u32,
    reason: u8,
    immediate: bool,
) -> Pdu {
    let mut bhs = base_bhs(
        OP_LOGOUT_REQUEST | if immediate { BHS_IMMEDIATE } else { 0 },
        0x80 | (reason & 0x7F),
    );
    put_u32(&mut bhs, 16, itt);
    put_u16(&mut bhs, 20, cid);
    put_u32(&mut bhs, 24, cmd_sn);
    put_u32(&mut bhs, 28, exp_stat_sn);
    Pdu::new(bhs, Vec::new())
}

/// Logout Response builder.
#[must_use]
pub fn logout_response(
    itt: u32,
    stat_sn: u32,
    exp_cmd_sn: u32,
    max_cmd_sn: u32,
    response: u8,
    time2wait: u16,
    time2retain: u16,
) -> Pdu {
    let mut bhs = base_bhs(OP_LOGOUT_RESPONSE, 0x80);
    bhs[2] = response;
    put_u32(&mut bhs, 16, itt);
    put_u32(&mut bhs, 24, stat_sn);
    put_u32(&mut bhs, 28, exp_cmd_sn);
    put_u32(&mut bhs, 32, max_cmd_sn);
    put_u16(&mut bhs, 40, time2wait);
    put_u16(&mut bhs, 42, time2retain);
    Pdu::new(bhs, Vec::new())
}

/// Task Management Function Request builder.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn tmf_request(
    itt: u32,
    function: u8,
    referenced_task_tag: u32,
    cmd_sn: u32,
    exp_stat_sn: u32,
    ref_cmd_sn: u32,
    lun: u64,
    immediate: bool,
) -> Pdu {
    let mut bhs = base_bhs(
        OP_TMF_REQUEST | if immediate { BHS_IMMEDIATE } else { 0 },
        0x80 | (function & 0x7F),
    );
    put_u64(&mut bhs, 8, lun);
    put_u32(&mut bhs, 16, itt);
    put_u32(&mut bhs, 20, referenced_task_tag);
    put_u32(&mut bhs, 24, cmd_sn);
    put_u32(&mut bhs, 28, exp_stat_sn);
    put_u32(&mut bhs, 32, ref_cmd_sn);
    Pdu::new(bhs, Vec::new())
}

/// Task Management Function Response builder.
#[must_use]
pub fn tmf_response(itt: u32, stat_sn: u32, exp_cmd_sn: u32, max_cmd_sn: u32, response: u8) -> Pdu {
    let mut bhs = base_bhs(OP_TMF_RESPONSE, 0x80);
    bhs[2] = response;
    put_u32(&mut bhs, 16, itt);
    put_u32(&mut bhs, 24, stat_sn);
    put_u32(&mut bhs, 28, exp_cmd_sn);
    put_u32(&mut bhs, 32, max_cmd_sn);
    Pdu::new(bhs, Vec::new())
}

/// Reject builder. The data segment is the 48-byte header of the bad PDU.
#[must_use]
pub fn reject(
    stat_sn: u32,
    exp_cmd_sn: u32,
    max_cmd_sn: u32,
    reason: u8,
    bad_bhs: &[u8; BHS_LEN],
) -> Pdu {
    let mut bhs = base_bhs(OP_REJECT, 0x80);
    bhs[2] = reason;
    put_u32(&mut bhs, 16, RESERVED_TAG);
    put_u32(&mut bhs, 24, stat_sn);
    put_u32(&mut bhs, 28, exp_cmd_sn);
    put_u32(&mut bhs, 32, max_cmd_sn);
    Pdu::new(bhs, bad_bhs.to_vec())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn scsi_command_layout_matches_rfc() {
        let pdu = scsi_command(
            0x1122_3344,
            0,
            0xAABB_CCDD,
            7,
            3,
            &[0x28, 0, 0, 0, 0, 0, 0, 0, 1, 0],
            CMD_F | CMD_R,
            false,
            &[],
        );
        assert_eq!(pdu.opcode(), OP_SCSI_COMMAND);
        assert_eq!(pdu.bhs[8..16], [0; 8]);
        assert_eq!(get_u32(&pdu.bhs, 16), 0x1122_3344);
        assert_eq!(get_u32(&pdu.bhs, 20), 0xAABB_CCDD);
        assert_eq!(get_u32(&pdu.bhs, 24), 7);
        assert_eq!(get_u32(&pdu.bhs, 28), 3);
        assert_eq!(pdu.bhs[32], 0x28);
        let encoded = pdu.encode(false, false);
        assert_eq!(encoded.len(), 48);
        assert_eq!(get_u24(&encoded, 5), 0);
    }

    #[test]
    fn encoding_digests_covers_header_and_padded_data() {
        let mut pdu = scsi_data_in(
            DataInHeader {
                itt: 1,
                ttt: RESERVED_TAG,
                stat_sn: 4,
                exp_cmd_sn: 2,
                max_cmd_sn: 129,
                data_sn: 0,
                buffer_offset: 0,
                residual_flags: 0,
                residual_count: 0,
                status: 0,
                byte1: DATA_IN_F | DATA_IN_STATUS,
            },
            &[1, 2, 3, 4, 5],
        );
        pdu.bhs[6] = 0xEE; // overwritten by encode
        let encoded = pdu.encode(true, true);
        // BHS 48 + header digest 4 + padded data 8 + data digest 4
        assert_eq!(encoded.len(), 64);
        assert_eq!(get_u24(&encoded, 5), 5);
        assert_eq!(&encoded[48..52], &digest_bytes(&encoded[..48]));
        let padded = [1, 2, 3, 4, 5, 0, 0, 0];
        assert_eq!(&encoded[52..60], &padded);
        assert_eq!(&encoded[60..64], &digest_bytes(&padded));
    }

    #[test]
    fn encode_without_digests_pads_data() {
        let pdu = Pdu::new([0; BHS_LEN], vec![9, 8, 7]);
        let encoded = pdu.encode(false, false);
        assert_eq!(encoded.len(), 52);
        assert_eq!(&encoded[48..52], &[9, 8, 7, 0]);
    }

    #[test]
    fn read_pdu_roundtrips_with_and_without_digests() {
        let pdu = nop_in(10, RESERVED_TAG, 0, 1, 2, 3, b"hello");
        for (hd, dd) in [(false, false), (true, false), (false, true), (true, true)] {
            let bytes = pdu.encode(hd, dd);
            let mut cursor = std::io::Cursor::new(bytes);
            let decoded = read_pdu(&mut cursor, hd, dd, 1024).unwrap();
            let mut expected = pdu.clone();
            set_u24(&mut expected.bhs, 5, expected.data.len());
            assert_eq!(decoded, expected);
        }
    }

    #[test]
    fn read_pdu_rejects_bad_digests() {
        let pdu = nop_in(10, RESERVED_TAG, 0, 1, 2, 3, b"hello");
        let mut bytes = pdu.encode(true, true);
        bytes[10] ^= 0x01;
        let err = read_pdu(&mut std::io::Cursor::new(bytes), true, true, 1024).unwrap_err();
        assert!(matches!(err, PduReadError::HeaderDigestMismatch));

        let mut bytes = pdu.encode(false, true);
        bytes[49] ^= 0x01;
        let err = read_pdu(&mut std::io::Cursor::new(bytes), false, true, 1024).unwrap_err();
        assert!(matches!(err, PduReadError::DataDigestMismatch { .. }));
    }

    #[test]
    fn read_pdu_rejects_oversized_data_segment() {
        let mut bhs = [0_u8; BHS_LEN];
        bhs[0] = OP_SCSI_DATA_OUT;
        set_u24(&mut bhs, 5, 70000);
        let err = read_pdu(&mut std::io::Cursor::new(bhs), false, false, 65536).unwrap_err();
        assert!(matches!(err, PduReadError::DataSegmentTooLarge { .. }));
    }

    #[test]
    fn zero_length_data_has_no_data_digest() {
        let pdu = scsi_response(5, 1, 2, 130, 0, 0, 0, 0, 0, None);
        let bytes = pdu.encode(false, true);
        assert_eq!(bytes.len(), 48);
        let decoded = read_pdu(&mut std::io::Cursor::new(bytes), false, true, 1024).unwrap();
        assert_eq!(decoded, pdu);
    }

    #[test]
    fn scsi_response_layout_and_autosense() {
        let sense = [
            0x70_u8, 0, 0x05, 0, 0, 0, 0, 0x0A, 0x24, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ];
        let pdu = scsi_response(
            0xCAFE,
            9,
            12,
            139,
            0,
            SCSI_STATUS_CHECK_CONDITION,
            SCSI_RESPONSE_UNDERFLOW,
            0x1234,
            0,
            Some(&sense),
        );
        assert_eq!(pdu.bhs[0], 0x21);
        assert_eq!(pdu.bhs[1], 0x80 | SCSI_RESPONSE_UNDERFLOW);
        assert_eq!(pdu.bhs[2], 0);
        assert_eq!(pdu.bhs[3], SCSI_STATUS_CHECK_CONDITION);
        assert_eq!(get_u32(&pdu.bhs, 36), 0);
        assert_eq!(get_u32(&pdu.bhs, 44), 0x1234);
        assert_eq!(get_u16(&pdu.data, 0), 18);
        assert_eq!(&pdu.data[2..], &sense);
    }

    #[test]
    fn r2t_layout() {
        let pdu = r2t(0xA, 0xB, 3, 4, 131, 2, 4096, 8192, 0);
        assert_eq!(pdu.bhs[0], 0x31);
        assert_eq!(pdu.bhs[1], 0x80);
        assert_eq!(get_u32(&pdu.bhs, 16), 0xA);
        assert_eq!(get_u32(&pdu.bhs, 20), 0xB);
        assert_eq!(get_u32(&pdu.bhs, 24), 3);
        assert_eq!(get_u32(&pdu.bhs, 36), 2);
        assert_eq!(get_u32(&pdu.bhs, 40), 4096);
        assert_eq!(get_u32(&pdu.bhs, 44), 8192);
        assert!(pdu.data.is_empty());
    }

    #[test]
    fn reject_layout() {
        let bad = [0xAB_u8; 48];
        let pdu = reject(7, 8, 135, REJECT_DATA_DIGEST_ERROR, &bad);
        assert_eq!(pdu.bhs[0], 0x3F);
        assert_eq!(pdu.bhs[1], 0x80);
        assert_eq!(pdu.bhs[2], REJECT_DATA_DIGEST_ERROR);
        assert_eq!(get_u32(&pdu.bhs, 16), RESERVED_TAG);
        assert_eq!(get_u32(&pdu.bhs, 24), 7);
        assert_eq!(pdu.data, bad);
    }

    #[test]
    fn login_and_logout_layouts() {
        let pdu = login_request(
            0x55,
            [1, 2, 3, 4, 5, 6],
            0,
            0,
            17,
            0,
            0,
            0,
            0,
            1,
            true,
            false,
            b"a=b\0",
        );
        assert_eq!(pdu.bhs[0], 0x43);
        assert_eq!(pdu.bhs[1], 0x80 | 0x01);
        assert_eq!(pdu.bhs[8..14], [1, 2, 3, 4, 5, 6]);
        assert_eq!(get_u32(&pdu.bhs, 24), 17);

        let response = login_response(
            LoginResponseHeader {
                itt: 0x55,
                isid: [1, 2, 3, 4, 5, 6],
                tsih: 0x1234,
                stat_sn: 0,
                exp_cmd_sn: 18,
                max_cmd_sn: 145,
                version_max: 0,
                version_active: 0,
                csg: 1,
                nsg: 3,
                transit: true,
                continue_flag: false,
                status_class: 0,
                status_detail: 0,
            },
            b"k=v\0",
        );
        assert_eq!(response.bhs[0], 0x23);
        assert_eq!(response.bhs[1], 0x87);
        assert_eq!(response.bhs[36], 0);
        assert_eq!(get_u16(&response.bhs, 14), 0x1234);

        let logout = logout_request(4, 1, 5, 2, LOGOUT_CLOSE_SESSION, false);
        assert_eq!(logout.bhs[0], 0x06);
        assert_eq!(logout.bhs[1], 0x80);
        assert_eq!(get_u16(&logout.bhs, 20), 1);
        let logout_resp = logout_response(4, 1, 2, 130, 0, 0, 0);
        assert_eq!(logout_resp.bhs[0], 0x26);
        assert_eq!(logout_resp.bhs[1], 0x80);
        assert_eq!(logout_resp.bhs[2], 0);
    }
}
