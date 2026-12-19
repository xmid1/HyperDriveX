//! SCSI block-device command layer for the iSCSI target (SBC-3 subset).
//!
//! [`ScsiDevice`] validates CDBs, tracks unit attentions and sense data, and
//! translates commands into calls on a [`BlockBackend`]. It is deliberately
//! independent of the iSCSI transport so it can be unit tested directly.

#![forbid(unsafe_code)]

use std::collections::VecDeque;
use std::fmt;

use crate::pdu::{
    get_u16, get_u32, get_u64, put_u16, SCSI_RESPONSE_OVERFLOW, SCSI_RESPONSE_UNDERFLOW,
    SCSI_STATUS_BUSY, SCSI_STATUS_CHECK_CONDITION, SCSI_STATUS_GOOD,
};

/// Largest logical block transfer (read, write, verify, write-same) accepted.
pub const MAX_TRANSFER_BYTES: u32 = 16 * 1024 * 1024;
const UNMAP_CHUNK_BLOCKS: u32 = 1024;
const READ_CHUNK_BLOCKS: usize = 1024;
const READ_CHUNK_BYTES: usize = 1024 * 1024;
const WRITE_SAME_CHUNK_BYTES: usize = 1024 * 1024;

const OP_TEST_UNIT_READY: u8 = 0x00;
const OP_REQUEST_SENSE: u8 = 0x03;
const OP_READ_6: u8 = 0x08;
const OP_WRITE_6: u8 = 0x0A;
const OP_INQUIRY: u8 = 0x12;
const OP_MODE_SELECT_6: u8 = 0x15;
const OP_MODE_SENSE_6: u8 = 0x1A;
const OP_START_STOP_UNIT: u8 = 0x1B;
const OP_PREVENT_ALLOW: u8 = 0x1E;
const OP_READ_CAPACITY_10: u8 = 0x25;
const OP_READ_10: u8 = 0x28;
const OP_WRITE_10: u8 = 0x2A;
const OP_VERIFY_10: u8 = 0x2F;
const OP_SYNCHRONIZE_CACHE_10: u8 = 0x35;
const OP_WRITE_SAME_10: u8 = 0x41;
const OP_UNMAP: u8 = 0x42;
const OP_MODE_SELECT_10: u8 = 0x55;
const OP_MODE_SENSE_10: u8 = 0x5A;
const OP_READ_16: u8 = 0x88;
const OP_WRITE_16: u8 = 0x8A;
const OP_VERIFY_16: u8 = 0x8F;
const OP_SYNCHRONIZE_CACHE_16: u8 = 0x91;
const OP_WRITE_SAME_16: u8 = 0x93;
const OP_SERVICE_ACTION_IN_16: u8 = 0x9E;
const OP_REPORT_LUNS: u8 = 0xA0;
const SA_READ_CAPACITY_16: u8 = 0x10;

const SENSE_NOT_READY: Sense = Sense::new(0x02, 0x04, 0x02);
const SENSE_LBA_OUT_OF_RANGE: Sense = Sense::new(0x05, 0x21, 0x00);
const SENSE_INVALID_OPCODE: Sense = Sense::new(0x05, 0x20, 0x00);
const SENSE_INVALID_FIELD: Sense = Sense::new(0x05, 0x24, 0x00);
const SENSE_LUN_NOT_SUPPORTED: Sense = Sense::new(0x05, 0x25, 0x00);
const SENSE_WRITE_PROTECTED: Sense = Sense::new(0x07, 0x27, 0x00);
const SENSE_MISCOMPARE: Sense = Sense::new(0x0E, 0x1D, 0x00);
const SENSE_INTERNAL: Sense = Sense::new(0x04, 0x44, 0x00);
const SENSE_TIMEOUT: Sense = Sense::new(0x0B, 0x00, 0x00);
const SENSE_MEDIUM_READ: Sense = Sense::new(0x03, 0x11, 0x00);
const SENSE_MEDIUM_WRITE: Sense = Sense::new(0x03, 0x0C, 0x00);
const SENSE_TRIM_NOT_ALLOWED: Sense = Sense::new(0x05, 0x20, 0x00);

const UA_POWER_ON: Sense = Sense::new(0x06, 0x29, 0x00);
const UA_MEDIUM_CHANGED: Sense = Sense::new(0x06, 0x28, 0x00);
const UA_CAPACITY_CHANGED: Sense = Sense::new(0x06, 0x2A, 0x09);

/// Geometry and readiness of the exported block device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Geometry {
    pub block_size: u32,
    pub total_blocks: u64,
    pub read_only: bool,
    pub trim_allowed: bool,
    pub connected: bool,
}

/// Backend error mapped to SCSI status/sense by [`ScsiDevice`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendError {
    NotConnected,
    OutOfRange,
    ReadOnly,
    TrimNotAllowed,
    Timeout,
    Unsupported,
    Busy,
    MediumError,
    Internal,
}

impl fmt::Display for BackendError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::NotConnected => "backend is not connected",
            Self::OutOfRange => "backend LBA range is out of bounds",
            Self::ReadOnly => "backend is read-only",
            Self::TrimNotAllowed => "backend does not allow trim",
            Self::Timeout => "backend request timed out",
            Self::Unsupported => "backend operation is unsupported",
            Self::Busy => "backend is busy",
            Self::MediumError => "backend reported a medium error",
            Self::Internal => "backend reported an internal error",
        };
        formatter.write_str(text)
    }
}

impl std::error::Error for BackendError {}

/// Block backend exported as a SCSI logical unit.
pub trait BlockBackend: Send + Sync {
    /// Returns the current geometry and connection state.
    fn geometry(&self) -> Geometry;
    /// Reads `blocks` logical blocks starting at `lba` into `out`.
    fn read(&self, lba: u64, blocks: u32, out: &mut [u8]) -> Result<(), BackendError>;
    /// Writes `data` as `blocks` logical blocks starting at `lba`.
    fn write(&self, lba: u64, blocks: u32, data: &[u8], fua: bool) -> Result<(), BackendError>;
    /// Flushes volatile backend state to stable storage.
    fn flush(&self) -> Result<(), BackendError>;
    /// Unmaps (trims) `blocks` logical blocks starting at `lba`.
    fn unmap(&self, lba: u64, blocks: u32) -> Result<(), BackendError>;
}

/// SCSI sense triple (response code, sense key, ASC, ASCQ).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sense {
    pub key: u8,
    pub asc: u8,
    pub ascq: u8,
}

impl Sense {
    /// NO SENSE (key 0, ASC 0, ASCQ 0).
    pub const NO_SENSE: Self = Self::new(0, 0, 0);

    /// Creates a sense triple.
    #[must_use]
    pub const fn new(key: u8, asc: u8, ascq: u8) -> Self {
        Self { key, asc, ascq }
    }

    /// Encodes the 18-byte fixed-format sense data (`0x70`, key, `0x0A`, ASC/ASCQ).
    #[must_use]
    pub fn fixed(self) -> [u8; 18] {
        let mut data = [0_u8; 18];
        data[0] = 0x70;
        data[2] = self.key;
        data[7] = 0x0A;
        data[12] = self.asc;
        data[13] = self.ascq;
        data
    }
}

/// Result of executing a SCSI command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScsiCompletion {
    pub status: u8,
    /// Fixed-format 18-byte sense when `status` is CHECK CONDITION.
    pub sense: Option<[u8; 18]>,
    pub data_in: Vec<u8>,
    /// `SCSI_RESPONSE_OVERFLOW` / `SCSI_RESPONSE_UNDERFLOW` bits.
    pub residual_flags: u8,
    pub residual: u32,
}

impl ScsiCompletion {
    /// Returns whether the command completed with GOOD status.
    #[must_use]
    pub fn is_good(&self) -> bool {
        self.status == SCSI_STATUS_GOOD
    }
}

/// Kind of data-out transfer requested from the initiator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataOutKind {
    Write { lba: u64, blocks: u32, fua: bool },
    Unmap,
    ModeSelect,
    WriteSameUnmap { lba: u64, blocks: u32 },
    WriteSamePattern { lba: u64, blocks: u32 },
    VerifyCompare { lba: u64, blocks: u32 },
}

/// Plan for a command that needs a data-out transfer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DataOutPlan {
    pub expected_len: u32,
    pub kind: DataOutKind,
}

/// Outcome of planning a SCSI command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandPlan {
    Complete(ScsiCompletion),
    NeedData(DataOutPlan),
}

/// SCSI logical unit state: unit attentions, last sense, observed geometry.
#[derive(Clone, Debug)]
pub struct ScsiDevice {
    uas: VecDeque<Sense>,
    last_sense: [u8; 18],
    last_geometry: Geometry,
}

impl ScsiDevice {
    /// Creates a device with a power-on unit attention queued.
    #[must_use]
    pub fn new(geometry: Geometry) -> Self {
        let mut uas = VecDeque::new();
        uas.push_back(UA_POWER_ON);
        Self {
            uas,
            last_sense: Sense::NO_SENSE.fixed(),
            last_geometry: geometry,
        }
    }

    /// Returns the last observed geometry.
    #[must_use]
    pub fn geometry(&self) -> Geometry {
        self.last_geometry
    }

    /// Returns whether a unit attention is pending.
    #[must_use]
    pub fn has_pending_unit_attention(&self) -> bool {
        !self.uas.is_empty()
    }

    /// Observes new geometry and queues unit attentions for medium/capacity changes.
    pub fn observe_geometry(&mut self, geometry: Geometry) {
        let previous = self.last_geometry;
        if !previous.connected && geometry.connected {
            self.push_ua(UA_MEDIUM_CHANGED);
        } else if previous.connected
            && geometry.connected
            && (previous.total_blocks != geometry.total_blocks
                || previous.block_size != geometry.block_size)
        {
            self.push_ua(UA_CAPACITY_CHANGED);
        }
        self.last_geometry = geometry;
    }

    fn push_ua(&mut self, sense: Sense) {
        if !self.uas.contains(&sense) {
            self.uas.push_back(sense);
        }
    }

    fn check_condition(&mut self, sense: Sense) -> ScsiCompletion {
        let fixed = sense.fixed();
        self.last_sense = fixed;
        ScsiCompletion {
            status: SCSI_STATUS_CHECK_CONDITION,
            sense: Some(fixed),
            data_in: Vec::new(),
            residual_flags: 0,
            residual: 0,
        }
    }

    const fn busy() -> ScsiCompletion {
        ScsiCompletion {
            status: SCSI_STATUS_BUSY,
            sense: None,
            data_in: Vec::new(),
            residual_flags: 0,
            residual: 0,
        }
    }

    fn normal(&self, mut data_in: Vec<u8>, edtl: u32, spdtl: u32) -> ScsiCompletion {
        let (residual_flags, residual) = if spdtl > edtl {
            data_in.truncate(edtl as usize);
            (SCSI_RESPONSE_OVERFLOW, spdtl - edtl)
        } else if spdtl < edtl {
            (SCSI_RESPONSE_UNDERFLOW, edtl - spdtl)
        } else {
            (0, 0)
        };
        ScsiCompletion {
            status: SCSI_STATUS_GOOD,
            sense: None,
            data_in,
            residual_flags,
            residual,
        }
    }

    fn data_out_good(&self, edtl: u32, spdtl: u32) -> ScsiCompletion {
        let (residual_flags, residual) = if spdtl < edtl {
            (SCSI_RESPONSE_UNDERFLOW, edtl - spdtl)
        } else {
            (0, 0)
        };
        ScsiCompletion {
            status: SCSI_STATUS_GOOD,
            sense: None,
            data_in: Vec::new(),
            residual_flags,
            residual,
        }
    }

    fn map_backend_error(&mut self, error: BackendError, write: bool) -> ScsiCompletion {
        match error {
            BackendError::NotConnected => self.check_condition(SENSE_NOT_READY),
            BackendError::OutOfRange => self.check_condition(SENSE_LBA_OUT_OF_RANGE),
            BackendError::ReadOnly => self.check_condition(SENSE_WRITE_PROTECTED),
            BackendError::TrimNotAllowed => self.check_condition(SENSE_TRIM_NOT_ALLOWED),
            BackendError::Timeout => self.check_condition(SENSE_TIMEOUT),
            BackendError::Unsupported => self.check_condition(SENSE_INVALID_FIELD),
            BackendError::Busy => Self::busy(),
            BackendError::MediumError => self.check_condition(if write {
                SENSE_MEDIUM_WRITE
            } else {
                SENSE_MEDIUM_READ
            }),
            BackendError::Internal => self.check_condition(SENSE_INTERNAL),
        }
    }

    fn range_ok(lba: u64, blocks: u32, total_blocks: u64) -> bool {
        match lba.checked_add(u64::from(blocks)) {
            Some(end) => end <= total_blocks,
            None => false,
        }
    }

    /// Computes and validates the byte count for `blocks` logical blocks.
    fn io_len(&mut self, geometry: &Geometry, blocks: u32) -> Result<u32, ScsiCompletion> {
        if blocks == 0 {
            return Ok(0);
        }
        if geometry.block_size == 0 {
            return Err(self.check_condition(SENSE_INTERNAL));
        }
        let bytes = u64::from(blocks) * u64::from(geometry.block_size);
        if bytes > u64::from(MAX_TRANSFER_BYTES) {
            return Err(self.check_condition(SENSE_INVALID_FIELD));
        }
        u32::try_from(bytes).map_err(|_| self.check_condition(SENSE_INVALID_FIELD))
    }

    fn cdb_group_valid(cdb: &[u8; 16]) -> bool {
        // Group codes 0 (6 bytes), 1/2 (10 bytes), 4 (16 bytes), 5 (12 bytes).
        matches!(cdb[0] >> 5, 0 | 1 | 2 | 4 | 5)
    }

    /// Plans a SCSI command: validates the CDB, queues/returns status, executes
    /// reads immediately, or returns a [`DataOutPlan`] for write-type commands.
    #[allow(clippy::too_many_lines)]
    pub fn plan_command(
        &mut self,
        backend: &dyn BlockBackend,
        lun: u64,
        edtl: u32,
        cdb: &[u8; 16],
    ) -> CommandPlan {
        self.observe_geometry(backend.geometry());
        let geometry = self.last_geometry;
        let opcode = cdb[0];

        let exempt = matches!(opcode, OP_INQUIRY | OP_REPORT_LUNS | OP_REQUEST_SENSE);
        if !exempt {
            if let Some(ua) = self.uas.pop_front() {
                return CommandPlan::Complete(self.check_condition(ua));
            }
        }
        if lun != 0 {
            return CommandPlan::Complete(self.check_condition(SENSE_LUN_NOT_SUPPORTED));
        }
        if !Self::cdb_group_valid(cdb) {
            return CommandPlan::Complete(self.check_condition(SENSE_INVALID_FIELD));
        }

        let completion = match opcode {
            OP_TEST_UNIT_READY => {
                if geometry.connected {
                    self.normal(Vec::new(), edtl, 0)
                } else {
                    self.check_condition(SENSE_NOT_READY)
                }
            }
            OP_REQUEST_SENSE => {
                let allocation = usize::from(cdb[4]);
                let mut data = self.last_sense.to_vec();
                data.truncate(allocation);
                let spdtl = data.len() as u32;
                self.last_sense = Sense::NO_SENSE.fixed();
                self.normal(data, edtl, spdtl)
            }
            OP_INQUIRY => self.plan_inquiry(cdb, edtl),
            OP_REPORT_LUNS => self.plan_report_luns(cdb, edtl),
            OP_READ_CAPACITY_10 => self.plan_read_capacity_10(cdb, &geometry, edtl),
            OP_SERVICE_ACTION_IN_16 if (cdb[1] & 0x1F) == SA_READ_CAPACITY_16 => {
                self.plan_read_capacity_16(cdb, &geometry, edtl)
            }
            OP_READ_6 | OP_READ_10 | OP_READ_16 => {
                return self.plan_read(backend, &geometry, opcode, cdb, edtl);
            }
            OP_WRITE_6 | OP_WRITE_10 | OP_WRITE_16 => {
                return self.plan_write(&geometry, opcode, cdb, edtl);
            }
            OP_SYNCHRONIZE_CACHE_10 => {
                if (cdb[1] & !0x02) != 0 {
                    self.check_condition(SENSE_INVALID_FIELD)
                } else if !geometry.connected {
                    self.check_condition(SENSE_NOT_READY)
                } else {
                    match backend.flush() {
                        Ok(()) => self.normal(Vec::new(), edtl, 0),
                        Err(error) => self.map_backend_error(error, true),
                    }
                }
            }
            OP_SYNCHRONIZE_CACHE_16 => {
                if (cdb[1] & !0x02) != 0 {
                    self.check_condition(SENSE_INVALID_FIELD)
                } else if !geometry.connected {
                    self.check_condition(SENSE_NOT_READY)
                } else {
                    match backend.flush() {
                        Ok(()) => self.normal(Vec::new(), edtl, 0),
                        Err(error) => self.map_backend_error(error, true),
                    }
                }
            }
            OP_MODE_SENSE_6 => self.plan_mode_sense_6(cdb, &geometry, edtl),
            OP_MODE_SENSE_10 => self.plan_mode_sense_10(cdb, &geometry, edtl),
            OP_MODE_SELECT_6 | OP_MODE_SELECT_10 => {
                let param_len = if opcode == OP_MODE_SELECT_6 {
                    u32::from(cdb[4])
                } else {
                    u32::from(get_u16(cdb, 7))
                };
                if param_len == 0 {
                    self.normal(Vec::new(), edtl, 0)
                } else if param_len > edtl {
                    self.check_condition(SENSE_INVALID_FIELD)
                } else {
                    return CommandPlan::NeedData(DataOutPlan {
                        expected_len: param_len,
                        kind: DataOutKind::ModeSelect,
                    });
                }
            }
            OP_START_STOP_UNIT | OP_PREVENT_ALLOW => self.normal(Vec::new(), edtl, 0),
            OP_UNMAP => {
                if (cdb[1] & 0x01) != 0 {
                    self.check_condition(SENSE_INVALID_FIELD)
                } else if !geometry.connected {
                    self.check_condition(SENSE_NOT_READY)
                } else if geometry.read_only {
                    self.check_condition(SENSE_WRITE_PROTECTED)
                } else if !geometry.trim_allowed {
                    self.check_condition(SENSE_TRIM_NOT_ALLOWED)
                } else {
                    let param_len = u32::from(get_u16(cdb, 7));
                    if param_len == 0 {
                        self.data_out_good(edtl, 0)
                    } else if param_len > edtl {
                        self.check_condition(SENSE_INVALID_FIELD)
                    } else {
                        return CommandPlan::NeedData(DataOutPlan {
                            expected_len: param_len,
                            kind: DataOutKind::Unmap,
                        });
                    }
                }
            }
            OP_WRITE_SAME_10 | OP_WRITE_SAME_16 => {
                return self.plan_write_same(backend, &geometry, opcode, cdb, edtl);
            }
            OP_VERIFY_10 | OP_VERIFY_16 => {
                return self.plan_verify(backend, &geometry, opcode, cdb, edtl);
            }
            _ => self.check_condition(SENSE_INVALID_OPCODE),
        };
        CommandPlan::Complete(completion)
    }

    fn plan_inquiry(&mut self, cdb: &[u8; 16], edtl: u32) -> ScsiCompletion {
        let evpd = cdb[1] & 0x01 != 0;
        if (cdb[1] & !0x01) != 0 {
            return self.check_condition(SENSE_INVALID_FIELD);
        }
        let page = cdb[2];
        let allocation = usize::from(cdb[4]);
        let mut data = if !evpd {
            if page != 0 {
                return self.check_condition(SENSE_INVALID_FIELD);
            }
            inquiry_standard()
        } else {
            match page {
                0x00 => vec![0x00, 0x00, 0x00, 0x03, 0x00, 0x80, 0x83],
                0x80 => {
                    let serial = b"HYPERDRV-ISCSI-0001";
                    let mut page_data = vec![0x00, 0x80, 0x00, serial.len() as u8];
                    page_data.extend_from_slice(serial);
                    page_data
                }
                0x83 => inquiry_vpd_83(),
                _ => return self.check_condition(SENSE_INVALID_FIELD),
            }
        };
        data.truncate(allocation);
        let spdtl = data.len() as u32;
        self.normal(data, edtl, spdtl)
    }

    fn plan_report_luns(&mut self, cdb: &[u8; 16], edtl: u32) -> ScsiCompletion {
        if cdb[1] > 2 {
            return self.check_condition(SENSE_INVALID_FIELD);
        }
        let allocation = get_u32(cdb, 6) as usize;
        let mut data = vec![0_u8; 16];
        put_u16(&mut data, 0, 0);
        data[0..4].copy_from_slice(&8_u32.to_be_bytes());
        data.truncate(allocation);
        let spdtl = data.len() as u32;
        self.normal(data, edtl, spdtl)
    }

    fn plan_read_capacity_10(
        &mut self,
        cdb: &[u8; 16],
        geometry: &Geometry,
        edtl: u32,
    ) -> ScsiCompletion {
        if (cdb[8] & 0x01) != 0 {
            return self.check_condition(SENSE_INVALID_FIELD);
        }
        if !geometry.connected {
            return self.check_condition(SENSE_NOT_READY);
        }
        let last_lba = geometry
            .total_blocks
            .saturating_sub(1)
            .min(u64::from(u32::MAX)) as u32;
        let mut data = Vec::with_capacity(8);
        data.extend_from_slice(&last_lba.to_be_bytes());
        data.extend_from_slice(&geometry.block_size.to_be_bytes());
        self.normal(data, edtl, 8)
    }

    fn plan_read_capacity_16(
        &mut self,
        cdb: &[u8; 16],
        geometry: &Geometry,
        edtl: u32,
    ) -> ScsiCompletion {
        if !geometry.connected {
            return self.check_condition(SENSE_NOT_READY);
        }
        let allocation = get_u32(cdb, 10) as usize;
        let mut data = vec![0_u8; 32];
        let last_lba = geometry.total_blocks.saturating_sub(1);
        data[0..8].copy_from_slice(&last_lba.to_be_bytes());
        data[8..12].copy_from_slice(&geometry.block_size.to_be_bytes());
        data.truncate(allocation);
        let spdtl = data.len() as u32;
        self.normal(data, edtl, spdtl)
    }

    fn plan_mode_sense_6(
        &mut self,
        cdb: &[u8; 16],
        geometry: &Geometry,
        edtl: u32,
    ) -> ScsiCompletion {
        let page = cdb[2] & 0x3F;
        let Some(pages) = mode_pages(page) else {
            return self.check_condition(SENSE_INVALID_FIELD);
        };
        let allocation = usize::from(cdb[4]);
        let total = 4 + pages.len();
        let mut data = Vec::with_capacity(total);
        data.push((total - 1) as u8);
        data.push(0);
        data.push(0x10 | if geometry.read_only { 0x80 } else { 0 });
        data.push(0);
        data.extend_from_slice(&pages);
        data.truncate(allocation);
        let spdtl = data.len() as u32;
        self.normal(data, edtl, spdtl)
    }

    fn plan_mode_sense_10(
        &mut self,
        cdb: &[u8; 16],
        geometry: &Geometry,
        edtl: u32,
    ) -> ScsiCompletion {
        let page = cdb[2] & 0x3F;
        let Some(pages) = mode_pages(page) else {
            return self.check_condition(SENSE_INVALID_FIELD);
        };
        let allocation = usize::from(get_u16(cdb, 7));
        let total = 8 + pages.len();
        let mut data = Vec::with_capacity(total);
        data.extend_from_slice(&((total - 2) as u16).to_be_bytes());
        data.push(0);
        data.push(0x10 | if geometry.read_only { 0x80 } else { 0 });
        data.push(0);
        data.push(0);
        data.extend_from_slice(&0_u16.to_be_bytes());
        data.extend_from_slice(&pages);
        data.truncate(allocation);
        let spdtl = data.len() as u32;
        self.normal(data, edtl, spdtl)
    }

    fn plan_read(
        &mut self,
        backend: &dyn BlockBackend,
        geometry: &Geometry,
        opcode: u8,
        cdb: &[u8; 16],
        edtl: u32,
    ) -> CommandPlan {
        if !geometry.connected {
            return CommandPlan::Complete(self.check_condition(SENSE_NOT_READY));
        }
        let (lba, blocks) = match opcode {
            OP_READ_6 => (
                (u64::from(cdb[1] & 0x1F) << 16) | (u64::from(cdb[2]) << 8) | u64::from(cdb[3]),
                {
                    let len = cdb[4];
                    if len == 0 {
                        256
                    } else {
                        u32::from(len)
                    }
                },
            ),
            OP_READ_10 => {
                if cdb[1] != 0 {
                    return CommandPlan::Complete(self.check_condition(SENSE_INVALID_FIELD));
                }
                (u64::from(get_u32(cdb, 2)), u32::from(get_u16(cdb, 7)))
            }
            _ => {
                if cdb[1] != 0 {
                    return CommandPlan::Complete(self.check_condition(SENSE_INVALID_FIELD));
                }
                (get_u64(cdb, 2), get_u32(cdb, 10))
            }
        };
        let bytes = match self.io_len(geometry, blocks) {
            Ok(bytes) => bytes,
            Err(completion) => return CommandPlan::Complete(completion),
        };
        if blocks > 0 && !Self::range_ok(lba, blocks, geometry.total_blocks) {
            return CommandPlan::Complete(self.check_condition(SENSE_LBA_OUT_OF_RANGE));
        }
        let mut buffer = vec![0_u8; bytes as usize];
        if bytes > 0 {
            if let Err(error) = backend.read(lba, blocks, &mut buffer) {
                return CommandPlan::Complete(self.map_backend_error(error, false));
            }
        }
        CommandPlan::Complete(self.normal(buffer, edtl, bytes))
    }

    fn plan_write(
        &mut self,
        geometry: &Geometry,
        opcode: u8,
        cdb: &[u8; 16],
        edtl: u32,
    ) -> CommandPlan {
        if !geometry.connected {
            return CommandPlan::Complete(self.check_condition(SENSE_NOT_READY));
        }
        let (lba, blocks, fua) = match opcode {
            OP_WRITE_6 => (
                (u64::from(cdb[1] & 0x1F) << 16) | (u64::from(cdb[2]) << 8) | u64::from(cdb[3]),
                {
                    let len = cdb[4];
                    if len == 0 {
                        256
                    } else {
                        u32::from(len)
                    }
                },
                false,
            ),
            OP_WRITE_10 => {
                if (cdb[1] & !0x08) != 0 {
                    return CommandPlan::Complete(self.check_condition(SENSE_INVALID_FIELD));
                }
                (
                    u64::from(get_u32(cdb, 2)),
                    u32::from(get_u16(cdb, 7)),
                    cdb[1] & 0x08 != 0,
                )
            }
            _ => {
                if (cdb[1] & !0x08) != 0 {
                    return CommandPlan::Complete(self.check_condition(SENSE_INVALID_FIELD));
                }
                (get_u64(cdb, 2), get_u32(cdb, 10), cdb[1] & 0x08 != 0)
            }
        };
        if blocks == 0 {
            return CommandPlan::Complete(self.normal(Vec::new(), edtl, 0));
        }
        if geometry.read_only {
            return CommandPlan::Complete(self.check_condition(SENSE_WRITE_PROTECTED));
        }
        let bytes = match self.io_len(geometry, blocks) {
            Ok(bytes) => bytes,
            Err(completion) => return CommandPlan::Complete(completion),
        };
        if !Self::range_ok(lba, blocks, geometry.total_blocks) {
            return CommandPlan::Complete(self.check_condition(SENSE_LBA_OUT_OF_RANGE));
        }
        if bytes > edtl {
            return CommandPlan::Complete(self.check_condition(SENSE_INVALID_FIELD));
        }
        CommandPlan::NeedData(DataOutPlan {
            expected_len: bytes,
            kind: DataOutKind::Write { lba, blocks, fua },
        })
    }

    fn plan_write_same(
        &mut self,
        backend: &dyn BlockBackend,
        geometry: &Geometry,
        opcode: u8,
        cdb: &[u8; 16],
        edtl: u32,
    ) -> CommandPlan {
        if (cdb[1] & !0x09) != 0 {
            return CommandPlan::Complete(self.check_condition(SENSE_INVALID_FIELD));
        }
        let unmap = cdb[1] & 0x08 != 0;
        let ndob = cdb[1] & 0x01 != 0;
        let (lba, blocks) = if opcode == OP_WRITE_SAME_10 {
            (u64::from(get_u32(cdb, 2)), u32::from(get_u16(cdb, 7)))
        } else {
            (get_u64(cdb, 2), get_u32(cdb, 10))
        };
        if blocks == 0 {
            return CommandPlan::Complete(self.normal(Vec::new(), edtl, 0));
        }
        if geometry.read_only {
            return CommandPlan::Complete(self.check_condition(SENSE_WRITE_PROTECTED));
        }
        if !geometry.connected {
            return CommandPlan::Complete(self.check_condition(SENSE_NOT_READY));
        }
        if !Self::range_ok(lba, blocks, geometry.total_blocks) {
            return CommandPlan::Complete(self.check_condition(SENSE_LBA_OUT_OF_RANGE));
        }
        if geometry.block_size == 0 {
            return CommandPlan::Complete(self.check_condition(SENSE_INTERNAL));
        }
        if unmap && geometry.trim_allowed {
            if ndob {
                let completion = self.unmap_and_complete(backend, &[(lba, blocks)], edtl, 0);
                return CommandPlan::Complete(completion);
            }
            if geometry.block_size > edtl {
                return CommandPlan::Complete(self.check_condition(SENSE_INVALID_FIELD));
            }
            return CommandPlan::NeedData(DataOutPlan {
                expected_len: geometry.block_size,
                kind: DataOutKind::WriteSameUnmap { lba, blocks },
            });
        }
        if ndob {
            return CommandPlan::Complete(self.check_condition(SENSE_INVALID_FIELD));
        }
        if geometry.block_size > edtl {
            return CommandPlan::Complete(self.check_condition(SENSE_INVALID_FIELD));
        }
        CommandPlan::NeedData(DataOutPlan {
            expected_len: geometry.block_size,
            kind: DataOutKind::WriteSamePattern { lba, blocks },
        })
    }

    fn plan_verify(
        &mut self,
        backend: &dyn BlockBackend,
        geometry: &Geometry,
        opcode: u8,
        cdb: &[u8; 16],
        edtl: u32,
    ) -> CommandPlan {
        if (cdb[1] & !0x02) != 0 {
            return CommandPlan::Complete(self.check_condition(SENSE_INVALID_FIELD));
        }
        let bytchk = cdb[1] & 0x02 != 0;
        let (lba, blocks) = if opcode == OP_VERIFY_10 {
            (u64::from(get_u32(cdb, 2)), u32::from(get_u16(cdb, 7)))
        } else {
            (get_u64(cdb, 2), get_u32(cdb, 10))
        };
        if !geometry.connected {
            return CommandPlan::Complete(self.check_condition(SENSE_NOT_READY));
        }
        if blocks == 0 {
            return CommandPlan::Complete(self.normal(Vec::new(), edtl, 0));
        }
        let bytes = match self.io_len(geometry, blocks) {
            Ok(bytes) => bytes,
            Err(completion) => return CommandPlan::Complete(completion),
        };
        if !Self::range_ok(lba, blocks, geometry.total_blocks) {
            return CommandPlan::Complete(self.check_condition(SENSE_LBA_OUT_OF_RANGE));
        }
        if !bytchk {
            return match self.verify_discard(backend, lba, blocks) {
                Ok(()) => CommandPlan::Complete(self.normal(Vec::new(), edtl, 0)),
                Err(error) => CommandPlan::Complete(self.map_backend_error(error, false)),
            };
        }
        if bytes > edtl {
            return CommandPlan::Complete(self.check_condition(SENSE_INVALID_FIELD));
        }
        CommandPlan::NeedData(DataOutPlan {
            expected_len: bytes,
            kind: DataOutKind::VerifyCompare { lba, blocks },
        })
    }

    /// Executes a command after its data-out payload has been received.
    #[allow(clippy::too_many_lines)]
    pub fn complete_data_out(
        &mut self,
        backend: &dyn BlockBackend,
        plan: DataOutPlan,
        data: &[u8],
        edtl: u32,
    ) -> ScsiCompletion {
        self.observe_geometry(backend.geometry());
        let geometry = self.last_geometry;
        let expected = plan.expected_len;
        if data.len() != expected as usize {
            return self.check_condition(SENSE_INVALID_FIELD);
        }
        match plan.kind {
            DataOutKind::Write { lba, blocks, fua } => {
                match backend.write(lba, blocks, data, fua) {
                    Ok(()) => self.data_out_good(edtl, expected),
                    Err(error) => self.map_backend_error(error, true),
                }
            }
            DataOutKind::Unmap => match self.parse_unmap(data, geometry.total_blocks) {
                Ok(ranges) => self.unmap_and_complete(backend, &ranges, edtl, expected),
                Err(sense) => self.check_condition(sense),
            },
            DataOutKind::ModeSelect => self.data_out_good(edtl, expected),
            DataOutKind::WriteSameUnmap { lba, blocks } => {
                if geometry.read_only {
                    return self.check_condition(SENSE_WRITE_PROTECTED);
                }
                self.unmap_and_complete(backend, &[(lba, blocks)], edtl, expected)
            }
            DataOutKind::WriteSamePattern { lba, blocks } => {
                if geometry.read_only {
                    return self.check_condition(SENSE_WRITE_PROTECTED);
                }
                match self.write_same_pattern(backend, lba, blocks, data) {
                    Ok(()) => self.data_out_good(edtl, expected),
                    Err(error) => self.map_backend_error(error, true),
                }
            }
            DataOutKind::VerifyCompare { lba, blocks } => {
                match self.verify_compare(backend, lba, blocks, data) {
                    Ok(()) => self.data_out_good(edtl, expected),
                    Err(CompareError::Mismatch) => self.check_condition(SENSE_MISCOMPARE),
                    Err(CompareError::Backend(error)) => self.map_backend_error(error, false),
                }
            }
        }
    }

    fn unmap_and_complete(
        &mut self,
        backend: &dyn BlockBackend,
        ranges: &[(u64, u32)],
        edtl: u32,
        spdtl: u32,
    ) -> ScsiCompletion {
        match self.run_unmap(backend, ranges) {
            Ok(()) => self.data_out_good(edtl, spdtl),
            Err(error) => self.map_backend_error(error, true),
        }
    }

    fn run_unmap(
        &self,
        backend: &dyn BlockBackend,
        ranges: &[(u64, u32)],
    ) -> Result<(), BackendError> {
        for &(lba, blocks) in ranges {
            let mut current = lba;
            let mut remaining = blocks;
            while remaining > 0 {
                let chunk = remaining.min(UNMAP_CHUNK_BLOCKS);
                backend.unmap(current, chunk)?;
                current += u64::from(chunk);
                remaining -= chunk;
            }
        }
        Ok(())
    }

    fn parse_unmap(&self, data: &[u8], total_blocks: u64) -> Result<Vec<(u64, u32)>, Sense> {
        if data.len() < 8 {
            return Err(SENSE_INVALID_FIELD);
        }
        let unmap_len = usize::from(get_u16(data, 0));
        if unmap_len < 6 {
            return Err(SENSE_INVALID_FIELD);
        }
        let declared_end = 2 + unmap_len;
        if declared_end > data.len() {
            return Err(SENSE_INVALID_FIELD);
        }
        let block_descriptor_len = usize::from(get_u16(data, 2));
        let descriptors_start: usize = 8;
        let Some(descriptors_end) = descriptors_start.checked_add(block_descriptor_len) else {
            return Err(SENSE_INVALID_FIELD);
        };
        if descriptors_end > declared_end {
            return Err(SENSE_INVALID_FIELD);
        }
        let region = &data[descriptors_start..descriptors_end];
        let mut ranges = Vec::new();
        for chunk in region.chunks_exact(16) {
            let lba = get_u64(chunk, 0);
            let blocks = get_u32(chunk, 8);
            if blocks == 0 {
                continue;
            }
            if !Self::range_ok(lba, blocks, total_blocks) {
                return Err(SENSE_LBA_OUT_OF_RANGE);
            }
            ranges.push((lba, blocks));
        }
        Ok(ranges)
    }

    fn write_same_pattern(
        &mut self,
        backend: &dyn BlockBackend,
        lba: u64,
        blocks: u32,
        pattern: &[u8],
    ) -> Result<(), BackendError> {
        let block_size_u32 = self.last_geometry.block_size;
        if block_size_u32 == 0 {
            return Err(BackendError::Internal);
        }
        let block_size = block_size_u32 as usize;
        if pattern.len() != block_size {
            return Err(BackendError::Internal);
        }
        let max_blocks = (WRITE_SAME_CHUNK_BYTES / block_size).clamp(1, READ_CHUNK_BLOCKS) as u32;
        let mut buffer = Vec::new();
        let mut current = lba;
        let mut remaining = blocks;
        while remaining > 0 {
            let chunk_blocks = remaining.min(max_blocks);
            let chunk_len = (chunk_blocks as usize)
                .checked_mul(block_size)
                .ok_or(BackendError::Internal)?;
            buffer.clear();
            buffer.resize(chunk_len, 0);
            let mut offset = 0;
            while offset < chunk_len {
                let take = (chunk_len - offset).min(block_size);
                buffer[offset..offset + take].copy_from_slice(&pattern[..take]);
                offset += take;
            }
            backend.write(current, chunk_blocks, &buffer, false)?;
            current += u64::from(chunk_blocks);
            remaining -= chunk_blocks;
        }
        Ok(())
    }

    fn verify_discard(
        &mut self,
        backend: &dyn BlockBackend,
        lba: u64,
        blocks: u32,
    ) -> Result<(), BackendError> {
        let block_size_u32 = self.last_geometry.block_size;
        if block_size_u32 == 0 {
            return Err(BackendError::Internal);
        }
        let block_size = block_size_u32 as usize;
        let max_blocks = (READ_CHUNK_BYTES / block_size).clamp(1, READ_CHUNK_BLOCKS) as u32;
        let mut buffer = Vec::new();
        let mut current = lba;
        let mut remaining = blocks;
        while remaining > 0 {
            let chunk_blocks = remaining.min(max_blocks);
            let chunk_len = (chunk_blocks as usize)
                .checked_mul(block_size)
                .ok_or(BackendError::Internal)?;
            buffer.clear();
            buffer.resize(chunk_len, 0);
            backend.read(current, chunk_blocks, &mut buffer)?;
            current += u64::from(chunk_blocks);
            remaining -= chunk_blocks;
        }
        Ok(())
    }

    fn verify_compare(
        &mut self,
        backend: &dyn BlockBackend,
        lba: u64,
        blocks: u32,
        data: &[u8],
    ) -> Result<(), CompareError> {
        let block_size_u32 = self.last_geometry.block_size;
        if block_size_u32 == 0 {
            return Err(CompareError::Backend(BackendError::Internal));
        }
        let block_size = block_size_u32 as usize;
        if data.len()
            != (blocks as usize)
                .checked_mul(block_size)
                .ok_or(CompareError::Backend(BackendError::Internal))?
        {
            return Err(CompareError::Backend(BackendError::Internal));
        }
        let max_blocks = (READ_CHUNK_BYTES / block_size).clamp(1, READ_CHUNK_BLOCKS) as u32;
        let mut buffer = Vec::new();
        let mut current = lba;
        let mut remaining = blocks;
        let mut offset = 0_usize;
        while remaining > 0 {
            let chunk_blocks = remaining.min(max_blocks);
            let chunk_len = (chunk_blocks as usize)
                .checked_mul(block_size)
                .ok_or(CompareError::Backend(BackendError::Internal))?;
            buffer.clear();
            buffer.resize(chunk_len, 0);
            backend
                .read(current, chunk_blocks, &mut buffer)
                .map_err(CompareError::Backend)?;
            let slice = data
                .get(offset..offset + chunk_len)
                .ok_or(CompareError::Backend(BackendError::Internal))?;
            if buffer.as_slice() != slice {
                return Err(CompareError::Mismatch);
            }
            offset += chunk_len;
            current += u64::from(chunk_blocks);
            remaining -= chunk_blocks;
        }
        Ok(())
    }
}

enum CompareError {
    Backend(BackendError),
    Mismatch,
}

fn inquiry_standard() -> Vec<u8> {
    let mut data = vec![0_u8; 36];
    data[0] = 0x00;
    data[1] = 0x00;
    data[2] = 0x05;
    data[3] = 0x02;
    data[4] = 31;
    data[7] = 0x02;
    data[8..16].copy_from_slice(b"HYPERDRV");
    data[16..32].copy_from_slice(b"X Mobile Disk   ");
    data[32..36].copy_from_slice(b"0100");
    data
}

fn inquiry_vpd_83() -> Vec<u8> {
    let mut page = vec![0x00, 0x83, 0x00, 0x00];
    let t10 = b"HYPERDRVHDX000001";
    page.push(0x52);
    page.push(0x01);
    page.push(0x00);
    page.push((4 + t10.len()) as u8);
    page.extend_from_slice(t10);
    let name = b"iqn.2026-01.local.hyperdrive:lun0";
    page.push(0x53);
    page.push(0x08);
    page.push(0x00);
    page.push((4 + name.len()) as u8);
    page.extend_from_slice(name);
    let length = (page.len() - 4) as u16;
    put_u16(&mut page, 2, length);
    page
}

fn mode_pages(page: u8) -> Option<Vec<u8>> {
    let mut page_08 = vec![0_u8; 20];
    page_08[0] = 0x08;
    page_08[1] = 0x12;
    // WCE (bit 0 of byte 2) = 0: write cache disabled (write-through).
    let mut page_0a = vec![0_u8; 12];
    page_0a[0] = 0x0A;
    page_0a[1] = 0x0A;
    let mut page_1c = vec![0_u8; 12];
    page_1c[0] = 0x1C;
    page_1c[1] = 0x0A;
    match page {
        0x08 => Some(page_08),
        0x0A => Some(page_0a),
        0x1C => Some(page_1c),
        0x3F => {
            let mut all = Vec::with_capacity(44);
            all.extend_from_slice(&page_08);
            all.extend_from_slice(&page_0a);
            all.extend_from_slice(&page_1c);
            Some(all)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::Mutex;

    use super::*;

    #[derive(Debug, Default)]
    struct Log {
        reads: Vec<(u64, u32)>,
        writes: Vec<(u64, u32, bool, usize)>,
        flushes: u32,
        unmaps: Vec<(u64, u32)>,
    }

    struct MockBackend {
        geometry: Mutex<Geometry>,
        data: Mutex<Vec<u8>>,
        log: Mutex<Log>,
        fail: Mutex<Option<BackendError>>,
    }

    impl MockBackend {
        fn new(geometry: Geometry) -> Self {
            let len = usize::try_from(geometry.total_blocks)
                .unwrap()
                .saturating_mul(geometry.block_size as usize);
            let mut data = vec![0_u8; len];
            for (index, byte) in data.iter_mut().enumerate() {
                *byte = (index % 251) as u8;
            }
            Self {
                geometry: Mutex::new(geometry),
                data: Mutex::new(data),
                log: Mutex::new(Log::default()),
                fail: Mutex::new(None),
            }
        }

        fn take_fail(&self) -> Option<BackendError> {
            self.fail.lock().unwrap().take()
        }

        fn set_geometry(&self, geometry: Geometry) {
            *self.geometry.lock().unwrap() = geometry;
        }

        fn set_fail(&self, error: BackendError) {
            *self.fail.lock().unwrap() = Some(error);
        }

        fn log(&self) -> std::sync::MutexGuard<'_, Log> {
            self.log.lock().unwrap()
        }

        fn block(&self, geometry: Geometry, start: usize, len: usize) -> (usize, usize) {
            let size = geometry.block_size as usize;
            let begin = start * size;
            (begin, begin + len * size)
        }
    }

    impl BlockBackend for MockBackend {
        fn geometry(&self) -> Geometry {
            *self.geometry.lock().unwrap()
        }

        fn read(&self, lba: u64, blocks: u32, out: &mut [u8]) -> Result<(), BackendError> {
            if let Some(error) = self.take_fail() {
                return Err(error);
            }
            let geometry = self.geometry();
            if !geometry.connected {
                return Err(BackendError::NotConnected);
            }
            let size = geometry.block_size as usize;
            let (start, end) = self.block(geometry, lba as usize, blocks as usize);
            if end > self.data.lock().unwrap().len() || out.len() != blocks as usize * size {
                return Err(BackendError::OutOfRange);
            }
            self.log().reads.push((lba, blocks));
            out.copy_from_slice(&self.data.lock().unwrap()[start..end]);
            Ok(())
        }

        fn write(&self, lba: u64, blocks: u32, data: &[u8], fua: bool) -> Result<(), BackendError> {
            if let Some(error) = self.take_fail() {
                return Err(error);
            }
            let geometry = self.geometry();
            if !geometry.connected {
                return Err(BackendError::NotConnected);
            }
            if geometry.read_only {
                return Err(BackendError::ReadOnly);
            }
            let size = geometry.block_size as usize;
            let (start, end) = self.block(geometry, lba as usize, blocks as usize);
            if end > self.data.lock().unwrap().len() || data.len() != blocks as usize * size {
                return Err(BackendError::OutOfRange);
            }
            self.log().writes.push((lba, blocks, fua, data.len()));
            self.data.lock().unwrap()[start..end].copy_from_slice(data);
            Ok(())
        }

        fn flush(&self) -> Result<(), BackendError> {
            if let Some(error) = self.take_fail() {
                return Err(error);
            }
            self.log().flushes += 1;
            Ok(())
        }

        fn unmap(&self, lba: u64, blocks: u32) -> Result<(), BackendError> {
            if let Some(error) = self.take_fail() {
                return Err(error);
            }
            let geometry = self.geometry();
            if !geometry.connected {
                return Err(BackendError::NotConnected);
            }
            if geometry.read_only {
                return Err(BackendError::ReadOnly);
            }
            if !geometry.trim_allowed {
                return Err(BackendError::TrimNotAllowed);
            }
            self.log().unmaps.push((lba, blocks));
            Ok(())
        }
    }

    fn geometry() -> Geometry {
        Geometry {
            block_size: 4096,
            total_blocks: 16,
            read_only: false,
            trim_allowed: true,
            connected: true,
        }
    }

    fn large_geometry() -> Geometry {
        Geometry {
            total_blocks: 2048,
            ..geometry()
        }
    }

    fn device_with_backend(backend: &MockBackend) -> ScsiDevice {
        let mut device = ScsiDevice::new(backend.geometry());
        let ua = complete(&mut device, backend, 0, 1, &cdb_test_unit_ready());
        assert_eq!(sense_of(&ua), Some((0x06, 0x29, 0x00)));
        device
    }

    fn cdb_test_unit_ready() -> [u8; 16] {
        let mut cdb = [0_u8; 16];
        cdb[0] = 0x00;
        cdb
    }

    fn cdb_inquiry(evpd: bool, page: u8, allocation: u8) -> [u8; 16] {
        let mut cdb = [0_u8; 16];
        cdb[0] = 0x12;
        cdb[1] = u8::from(evpd);
        cdb[2] = page;
        cdb[4] = allocation;
        cdb
    }

    fn cdb_request_sense(allocation: u8) -> [u8; 16] {
        let mut cdb = [0_u8; 16];
        cdb[0] = 0x03;
        cdb[4] = allocation;
        cdb
    }

    fn cdb_report_luns(select: u8, allocation: u32) -> [u8; 16] {
        let mut cdb = [0_u8; 16];
        cdb[0] = 0xA0;
        cdb[1] = select;
        cdb[6..10].copy_from_slice(&allocation.to_be_bytes());
        cdb
    }

    fn cdb_read_capacity_10(pmi: bool) -> [u8; 16] {
        let mut cdb = [0_u8; 16];
        cdb[0] = 0x25;
        cdb[8] = u8::from(pmi);
        cdb
    }

    fn cdb_read_capacity_16(allocation: u32) -> [u8; 16] {
        let mut cdb = [0_u8; 16];
        cdb[0] = 0x9E;
        cdb[1] = 0x10;
        cdb[10..14].copy_from_slice(&allocation.to_be_bytes());
        cdb
    }

    fn cdb_read_10(lba: u32, blocks: u16) -> [u8; 16] {
        let mut cdb = [0_u8; 16];
        cdb[0] = 0x28;
        cdb[2..6].copy_from_slice(&lba.to_be_bytes());
        cdb[7..9].copy_from_slice(&blocks.to_be_bytes());
        cdb
    }

    fn cdb_read_16(lba: u64, blocks: u32) -> [u8; 16] {
        let mut cdb = [0_u8; 16];
        cdb[0] = 0x88;
        cdb[2..10].copy_from_slice(&lba.to_be_bytes());
        cdb[10..14].copy_from_slice(&blocks.to_be_bytes());
        cdb
    }

    fn cdb_write_10(lba: u32, blocks: u16, fua: bool) -> [u8; 16] {
        let mut cdb = [0_u8; 16];
        cdb[0] = 0x2A;
        cdb[1] = if fua { 0x08 } else { 0 };
        cdb[2..6].copy_from_slice(&lba.to_be_bytes());
        cdb[7..9].copy_from_slice(&blocks.to_be_bytes());
        cdb
    }

    fn cdb_write_16(lba: u64, blocks: u32, fua: bool) -> [u8; 16] {
        let mut cdb = [0_u8; 16];
        cdb[0] = 0x8A;
        cdb[1] = if fua { 0x08 } else { 0 };
        cdb[2..10].copy_from_slice(&lba.to_be_bytes());
        cdb[10..14].copy_from_slice(&blocks.to_be_bytes());
        cdb
    }

    fn cdb_read_6(lba: u32, blocks: u8) -> [u8; 16] {
        let mut cdb = [0_u8; 16];
        cdb[0] = 0x08;
        cdb[1] = ((lba >> 16) & 0x1F) as u8;
        cdb[2] = (lba >> 8) as u8;
        cdb[3] = lba as u8;
        cdb[4] = blocks;
        cdb
    }

    fn cdb_mode_sense_6(page: u8, allocation: u8) -> [u8; 16] {
        let mut cdb = [0_u8; 16];
        cdb[0] = 0x1A;
        cdb[2] = page & 0x3F;
        cdb[4] = allocation;
        cdb
    }

    fn cdb_mode_sense_10(page: u8, allocation: u16) -> [u8; 16] {
        let mut cdb = [0_u8; 16];
        cdb[0] = 0x5A;
        cdb[2] = page & 0x3F;
        cdb[7..9].copy_from_slice(&allocation.to_be_bytes());
        cdb
    }

    fn cdb_mode_select_6(param_len: u8) -> [u8; 16] {
        let mut cdb = [0_u8; 16];
        cdb[0] = 0x15;
        cdb[4] = param_len;
        cdb
    }

    fn cdb_mode_select_10(param_len: u16) -> [u8; 16] {
        let mut cdb = [0_u8; 16];
        cdb[0] = 0x55;
        cdb[7..9].copy_from_slice(&param_len.to_be_bytes());
        cdb
    }

    fn cdb_simple(opcode: u8) -> [u8; 16] {
        let mut cdb = [0_u8; 16];
        cdb[0] = opcode;
        cdb
    }

    fn cdb_sync_cache_10(flags: u8) -> [u8; 16] {
        let mut cdb = [0_u8; 16];
        cdb[0] = 0x35;
        cdb[1] = flags;
        cdb
    }

    fn cdb_unmap(flags: u8, param_len: u16) -> [u8; 16] {
        let mut cdb = [0_u8; 16];
        cdb[0] = 0x42;
        cdb[1] = flags;
        cdb[7..9].copy_from_slice(&param_len.to_be_bytes());
        cdb
    }

    fn cdb_write_same_10(flags: u8, lba: u32, blocks: u16) -> [u8; 16] {
        let mut cdb = [0_u8; 16];
        cdb[0] = 0x41;
        cdb[1] = flags;
        cdb[2..6].copy_from_slice(&lba.to_be_bytes());
        cdb[7..9].copy_from_slice(&blocks.to_be_bytes());
        cdb
    }

    fn cdb_write_same_16(flags: u8, lba: u64, blocks: u32) -> [u8; 16] {
        let mut cdb = [0_u8; 16];
        cdb[0] = 0x93;
        cdb[1] = flags;
        cdb[2..10].copy_from_slice(&lba.to_be_bytes());
        cdb[10..14].copy_from_slice(&blocks.to_be_bytes());
        cdb
    }

    fn cdb_verify_10(flags: u8, lba: u32, blocks: u16) -> [u8; 16] {
        let mut cdb = [0_u8; 16];
        cdb[0] = 0x2F;
        cdb[1] = flags;
        cdb[2..6].copy_from_slice(&lba.to_be_bytes());
        cdb[7..9].copy_from_slice(&blocks.to_be_bytes());
        cdb
    }

    fn cdb_verify_16(flags: u8, lba: u64, blocks: u32) -> [u8; 16] {
        let mut cdb = [0_u8; 16];
        cdb[0] = 0x8F;
        cdb[1] = flags;
        cdb[2..10].copy_from_slice(&lba.to_be_bytes());
        cdb[10..14].copy_from_slice(&blocks.to_be_bytes());
        cdb
    }

    fn complete(
        device: &mut ScsiDevice,
        backend: &MockBackend,
        lun: u64,
        edtl: u32,
        cdb: &[u8; 16],
    ) -> ScsiCompletion {
        match device.plan_command(backend, lun, edtl, cdb) {
            CommandPlan::Complete(completion) => completion,
            CommandPlan::NeedData(plan) => {
                panic!("expected immediate completion, got data-out plan {plan:?}")
            }
        }
    }

    fn need_data(
        device: &mut ScsiDevice,
        backend: &MockBackend,
        lun: u64,
        edtl: u32,
        cdb: &[u8; 16],
    ) -> DataOutPlan {
        match device.plan_command(backend, lun, edtl, cdb) {
            CommandPlan::NeedData(plan) => plan,
            CommandPlan::Complete(completion) => {
                panic!("expected data-out plan, got {completion:?}")
            }
        }
    }

    fn sense_of(completion: &ScsiCompletion) -> Option<(u8, u8, u8)> {
        let sense = completion.sense?;
        assert_eq!(sense[0], 0x70);
        assert_eq!(sense[7], 0x0A);
        assert_eq!(completion.status, SCSI_STATUS_CHECK_CONDITION);
        Some((sense[2], sense[12], sense[13]))
    }

    fn assert_sense(completion: &ScsiCompletion, expected: (u8, u8, u8)) {
        assert_eq!(sense_of(completion), Some(expected));
    }

    fn build_unmap(descriptors: &[(u64, u32)], declared_bdl: Option<u16>) -> Vec<u8> {
        let mut body = Vec::new();
        for &(lba, blocks) in descriptors {
            body.extend_from_slice(&lba.to_be_bytes());
            body.extend_from_slice(&blocks.to_be_bytes());
            body.extend_from_slice(&0_u32.to_be_bytes());
        }
        let bdl = declared_bdl.unwrap_or(body.len() as u16);
        let mut data = vec![0_u8; 8];
        let unmap_len = 6_u32 + u32::from(bdl);
        data[0..2].copy_from_slice(&(unmap_len as u16).to_be_bytes());
        data[2..4].copy_from_slice(&bdl.to_be_bytes());
        data.extend_from_slice(&body);
        data
    }

    #[test]
    fn inquiry_pages_residuals_and_report_luns() {
        let backend = MockBackend::new(geometry());
        let mut device = device_with_backend(&backend);

        let standard = complete(&mut device, &backend, 0, 36, &cdb_inquiry(false, 0, 36));
        assert!(standard.is_good());
        assert_eq!(standard.data_in.len(), 36);
        assert_eq!(&standard.data_in[8..16], b"HYPERDRV");
        assert_eq!(&standard.data_in[16..32], b"X Mobile Disk   ");
        assert_eq!(&standard.data_in[32..36], b"0100");
        assert_eq!(standard.residual_flags, 0);

        let vpd = complete(&mut device, &backend, 0, 255, &cdb_inquiry(true, 0x00, 255));
        assert!(vpd.is_good());
        assert_eq!(&vpd.data_in[5..7], &[0x80, 0x83]);
        assert_eq!(vpd.residual_flags, SCSI_RESPONSE_UNDERFLOW);
        assert_eq!(vpd.residual, 255 - 7);

        let serial = complete(&mut device, &backend, 0, 64, &cdb_inquiry(true, 0x80, 64));
        assert!(serial.is_good());
        assert_eq!(&serial.data_in[4..], b"HYPERDRV-ISCSI-0001");

        let device_id = complete(&mut device, &backend, 0, 64, &cdb_inquiry(true, 0x83, 64));
        assert!(device_id.is_good());
        assert!(device_id
            .data_in
            .windows(b"iqn.2026-01.local.hyperdrive:lun0".len())
            .any(|window| window == b"iqn.2026-01.local.hyperdrive:lun0"));

        let overflow = complete(&mut device, &backend, 0, 8, &cdb_inquiry(false, 0, 36));
        assert!(overflow.is_good());
        assert_eq!(overflow.data_in.len(), 8);
        assert_eq!(overflow.residual_flags, SCSI_RESPONSE_OVERFLOW);
        assert_eq!(overflow.residual, 28);

        let truncated = complete(&mut device, &backend, 0, 36, &cdb_inquiry(false, 0, 5));
        assert!(truncated.is_good());
        assert_eq!(truncated.data_in.len(), 5);
        assert_eq!(truncated.residual_flags, SCSI_RESPONSE_UNDERFLOW);
        assert_eq!(truncated.residual, 31);

        let bad_page = complete(&mut device, &backend, 0, 36, &cdb_inquiry(true, 0x99, 36));
        assert_sense(&bad_page, (0x05, 0x24, 0x00));

        let mut bad_flags = cdb_inquiry(false, 0, 36);
        bad_flags[1] = 0x02;
        assert_sense(
            &complete(&mut device, &backend, 0, 36, &bad_flags),
            (0x05, 0x24, 0x00),
        );
        let mut bad_page_standard = cdb_inquiry(false, 1, 36);
        bad_page_standard[2] = 1;
        assert_sense(
            &complete(&mut device, &backend, 0, 36, &bad_page_standard),
            (0x05, 0x24, 0x00),
        );

        let luns = complete(&mut device, &backend, 0, 16, &cdb_report_luns(0, 16));
        assert!(luns.is_good());
        assert_eq!(luns.data_in.len(), 16);
        assert_eq!(&luns.data_in[0..4], &8_u32.to_be_bytes());
        assert_eq!(&luns.data_in[8..16], &[0_u8; 8]);
        assert_sense(
            &complete(&mut device, &backend, 0, 16, &cdb_report_luns(3, 16)),
            (0x05, 0x24, 0x00),
        );

        let bad_lun = complete(&mut device, &backend, 1, 16, &cdb_report_luns(0, 16));
        assert_sense(&bad_lun, (0x05, 0x25, 0x00));
    }

    #[test]
    fn request_sense_returns_last_sense_then_clears() {
        let backend = MockBackend::new(geometry());
        let mut device = device_with_backend(&backend);
        let check = complete(&mut device, &backend, 0, 0, &cdb_simple(0xA5));
        assert_sense(&check, (0x05, 0x20, 0x00));

        let sense = complete(&mut device, &backend, 0, 18, &cdb_request_sense(18));
        assert!(sense.is_good());
        assert_eq!(sense.data_in.len(), 18);
        assert_eq!(sense.data_in[0], 0x70);
        assert_eq!(sense.data_in[2], 0x05);
        assert_eq!(sense.data_in[12], 0x20);

        let cleared = complete(&mut device, &backend, 0, 18, &cdb_request_sense(18));
        assert!(cleared.is_good());
        assert_eq!(cleared.data_in[2], 0x00);
        assert_eq!(cleared.data_in[12], 0x00);

        let short = complete(&mut device, &backend, 0, 18, &cdb_request_sense(4));
        assert_eq!(short.data_in.len(), 4);
        assert_eq!(short.residual_flags, SCSI_RESPONSE_UNDERFLOW);
        assert_eq!(short.residual, 14);
    }

    #[test]
    fn unit_attentions_track_media_and_capacity_changes() {
        let backend = MockBackend::new(geometry());
        let mut device = ScsiDevice::new(backend.geometry());
        let first = complete(&mut device, &backend, 0, 0, &cdb_test_unit_ready());
        assert_sense(&first, (0x06, 0x29, 0x00));
        assert!(!device.has_pending_unit_attention());
        let second = complete(&mut device, &backend, 0, 0, &cdb_test_unit_ready());
        assert!(second.is_good());

        // Disconnect and reconnect.
        let disconnected = Geometry {
            connected: false,
            ..backend.geometry()
        };
        backend.set_geometry(disconnected);
        let not_ready = complete(&mut device, &backend, 0, 0, &cdb_test_unit_ready());
        assert_sense(&not_ready, (0x02, 0x04, 0x02));
        backend.set_geometry(geometry());
        let media_changed = complete(&mut device, &backend, 0, 0, &cdb_test_unit_ready());
        assert_sense(&media_changed, (0x06, 0x28, 0x00));
        let good = complete(&mut device, &backend, 0, 0, &cdb_test_unit_ready());
        assert!(good.is_good());

        // Capacity change while connected.
        let resized = Geometry {
            total_blocks: 32,
            ..geometry()
        };
        backend.set_geometry(resized);
        let changed = complete(&mut device, &backend, 0, 0, &cdb_test_unit_ready());
        assert_sense(&changed, (0x06, 0x2A, 0x09));
        // Re-observing the same geometry does not queue another UA.
        let good = complete(&mut device, &backend, 0, 0, &cdb_test_unit_ready());
        assert!(good.is_good());
        assert!(!device.has_pending_unit_attention());

        // Identical reconnect UA is deduplicated while still pending.
        backend.set_geometry(disconnected);
        device.observe_geometry(backend.geometry());
        backend.set_geometry(geometry());
        device.observe_geometry(backend.geometry());
        // The capacity changed back from 32 to 16 while disconnected, so only
        // the medium-changed UA is queued on reconnect.
        let ua = complete(&mut device, &backend, 0, 0, &cdb_test_unit_ready());
        assert_sense(&ua, (0x06, 0x28, 0x00));
        assert!(!device.has_pending_unit_attention());
    }

    #[test]
    fn capacity_and_read_write_paths() {
        let backend = MockBackend::new(geometry());
        let mut device = device_with_backend(&backend);

        let cap10 = complete(&mut device, &backend, 0, 8, &cdb_read_capacity_10(false));
        assert!(cap10.is_good());
        assert_eq!(cap10.data_in, {
            let mut expected = Vec::new();
            expected.extend_from_slice(&15_u32.to_be_bytes());
            expected.extend_from_slice(&4096_u32.to_be_bytes());
            expected
        });
        assert_sense(
            &complete(&mut device, &backend, 0, 8, &cdb_read_capacity_10(true)),
            (0x05, 0x24, 0x00),
        );

        let cap16 = complete(&mut device, &backend, 0, 32, &cdb_read_capacity_16(32));
        assert!(cap16.is_good());
        assert_eq!(&cap16.data_in[0..8], &15_u64.to_be_bytes());
        assert_eq!(&cap16.data_in[8..12], &4096_u32.to_be_bytes());
        let cap16_short = complete(&mut device, &backend, 0, 32, &cdb_read_capacity_16(12));
        assert_eq!(cap16_short.data_in.len(), 12);

        let first = complete(&mut device, &backend, 0, 8192, &cdb_read_10(0, 2));
        assert!(first.is_good());
        assert_eq!(first.data_in.len(), 8192);
        assert_eq!(first.data_in[0], 0);
        assert_eq!(first.data_in[4096], (4096 % 251) as u8);
        assert_eq!(backend.log().reads, vec![(0, 2)]);

        let partial = complete(&mut device, &backend, 0, 4096, &cdb_read_10(1, 2));
        assert!(partial.is_good());
        assert_eq!(partial.data_in.len(), 4096);
        assert_eq!(partial.residual_flags, SCSI_RESPONSE_OVERFLOW);
        assert_eq!(partial.residual, 4096);

        let read6 = complete(&mut device, &backend, 0, 8192, &cdb_read_6(2, 2));
        assert!(read6.is_good());
        assert_eq!(read6.data_in.len(), 8192);
        // READ(6) block count 0 means 256 blocks, which exceeds the 16-block device.
        assert_sense(
            &complete(&mut device, &backend, 0, 4096, &cdb_read_6(0, 0)),
            (0x05, 0x21, 0x00),
        );

        let read16 = complete(&mut device, &backend, 0, 4096, &cdb_read_16(3, 1));
        assert!(read16.is_good());
        assert_eq!(read16.data_in.len(), 4096);
        assert_sense(
            &complete(&mut device, &backend, 0, 4096, &cdb_read_16(16, 1)),
            (0x05, 0x21, 0x00),
        );

        // Writes request data-out.
        let plan = need_data(&mut device, &backend, 0, 8192, &cdb_write_10(4, 2, true));
        assert_eq!(plan.expected_len, 8192);
        assert_eq!(
            plan.kind,
            DataOutKind::Write {
                lba: 4,
                blocks: 2,
                fua: true
            }
        );
        let payload = vec![0xA5_u8; 8192];
        let done = device.complete_data_out(&backend, plan, &payload, 8192);
        assert!(done.is_good());
        assert_eq!(done.residual_flags, 0);
        assert_eq!(backend.log().writes, vec![(4, 2, true, 8192)]);
        let readback = complete(&mut device, &backend, 0, 8192, &cdb_read_10(4, 2));
        assert_eq!(readback.data_in, payload);

        // Underflow when EDTL exceeds transferred bytes.
        let plan = need_data(&mut device, &backend, 0, 12288, &cdb_write_16(6, 1, false));
        let done = device.complete_data_out(&backend, plan, &vec![0x11; 4096], 12288);
        assert!(done.is_good());
        assert_eq!(done.residual_flags, SCSI_RESPONSE_UNDERFLOW);
        assert_eq!(done.residual, 8192);

        // Mismatched payload length is rejected.
        let plan = need_data(&mut device, &backend, 0, 4096, &cdb_write_10(0, 1, false));
        let bad = device.complete_data_out(&backend, plan, &[0_u8; 10], 4096);
        assert_sense(&bad, (0x05, 0x24, 0x00));

        // Zero-block read returns good with empty data.
        let zero = complete(&mut device, &backend, 0, 0, &cdb_read_10(0, 0));
        assert!(zero.is_good());
        assert!(zero.data_in.is_empty());

        // Invalid CDB fields and group codes.
        let mut bad_read = cdb_read_10(0, 1);
        bad_read[1] = 0x01;
        assert_sense(
            &complete(&mut device, &backend, 0, 4096, &bad_read),
            (0x05, 0x24, 0x00),
        );
        let mut bad_write = cdb_write_10(0, 1, false);
        bad_write[1] = 0x10;
        assert_sense(
            &complete(&mut device, &backend, 0, 4096, &bad_write),
            (0x05, 0x24, 0x00),
        );
        let mut bad_group = cdb_read_10(0, 1);
        bad_group[0] = 0x68; // group code 3 is not valid for this device.
        assert_sense(
            &complete(&mut device, &backend, 0, 4096, &bad_group),
            (0x05, 0x24, 0x00),
        );
        // EDTL smaller than the write length is rejected.
        assert_sense(
            &complete(&mut device, &backend, 0, 4096, &cdb_write_10(0, 2, false)),
            (0x05, 0x24, 0x00),
        );
        // Transfer above MAX_TRANSFER_BYTES is rejected.
        assert_sense(
            &complete(&mut device, &backend, 0, 0, &cdb_read_16(0, 5000)),
            (0x05, 0x24, 0x00),
        );
        // Unsupported opcode (valid group code 5, undefined opcode) and an
        // invalid group code both report CHECK CONDITION with distinct ASCs.
        assert_sense(
            &complete(&mut device, &backend, 0, 0, &cdb_simple(0xA5)),
            (0x05, 0x20, 0x00),
        );
        assert_sense(
            &complete(&mut device, &backend, 0, 0, &cdb_simple(0xE5)),
            (0x05, 0x24, 0x00),
        );
    }

    #[test]
    fn backend_error_mapping_and_read_only_disconnected() {
        let backend = MockBackend::new(geometry());
        let mut device = device_with_backend(&backend);

        let cases = [
            (BackendError::MediumError, (0x03, 0x11, 0x00)),
            (BackendError::Timeout, (0x0B, 0x00, 0x00)),
            (BackendError::OutOfRange, (0x05, 0x21, 0x00)),
            (BackendError::ReadOnly, (0x07, 0x27, 0x00)),
            (BackendError::Unsupported, (0x05, 0x24, 0x00)),
            (BackendError::Internal, (0x04, 0x44, 0x00)),
            (BackendError::NotConnected, (0x02, 0x04, 0x02)),
            (BackendError::TrimNotAllowed, (0x05, 0x20, 0x00)),
        ];
        for (error, expected) in cases {
            backend.set_fail(error);
            let completion = complete(&mut device, &backend, 0, 4096, &cdb_read_10(0, 1));
            assert_sense(&completion, expected);
        }

        backend.set_fail(BackendError::Busy);
        let busy = complete(&mut device, &backend, 0, 4096, &cdb_read_10(0, 1));
        assert_eq!(busy.status, SCSI_STATUS_BUSY);
        assert!(busy.sense.is_none());

        // Write errors use the write-specific medium error sense.
        let plan = need_data(&mut device, &backend, 0, 4096, &cdb_write_10(0, 1, false));
        backend.set_fail(BackendError::MediumError);
        let failed = device.complete_data_out(&backend, plan, &[0_u8; 4096], 4096);
        assert_sense(&failed, (0x03, 0x0C, 0x00));

        // Flush errors.
        backend.set_fail(BackendError::Timeout);
        assert_sense(
            &complete(&mut device, &backend, 0, 0, &cdb_sync_cache_10(0)),
            (0x0B, 0x00, 0x00),
        );
        assert!(complete(&mut device, &backend, 0, 0, &cdb_sync_cache_10(0)).is_good());
        assert!(complete(&mut device, &backend, 0, 0, &cdb_simple(0x91)).is_good());
        assert_sense(
            &complete(&mut device, &backend, 0, 0, &cdb_sync_cache_10(0x01)),
            (0x05, 0x24, 0x00),
        );
        assert_eq!(backend.log().flushes, 2);

        // Read-only geometry blocks writes before data-out and reports WP.
        let read_only = Geometry {
            read_only: true,
            ..geometry()
        };
        backend.set_geometry(read_only);
        assert_sense(
            &complete(&mut device, &backend, 0, 4096, &cdb_write_10(0, 1, false)),
            (0x07, 0x27, 0x00),
        );
        let mut wp_sense = cdb_mode_sense_6(0x08, 64);
        wp_sense[2] = 0x08;
        let mode = complete(&mut device, &backend, 0, 64, &wp_sense);
        assert!(mode.is_good());
        assert_eq!(mode.data_in[2] & 0x80, 0x80);

        // Disconnected geometry reports NOT READY for I/O commands.
        let disconnected = Geometry {
            connected: false,
            ..geometry()
        };
        backend.set_geometry(disconnected);
        assert_sense(
            &complete(&mut device, &backend, 0, 4096, &cdb_read_10(0, 1)),
            (0x02, 0x04, 0x02),
        );
        assert_sense(
            &complete(&mut device, &backend, 0, 0, &cdb_sync_cache_10(0)),
            (0x02, 0x04, 0x02),
        );
        assert_sense(
            &complete(&mut device, &backend, 0, 8, &cdb_read_capacity_10(false)),
            (0x02, 0x04, 0x02),
        );
    }

    #[test]
    fn mode_sense_select_and_noop_commands() {
        let backend = MockBackend::new(geometry());
        let mut device = device_with_backend(&backend);

        let ms6 = complete(&mut device, &backend, 0, 64, &cdb_mode_sense_6(0x08, 24));
        assert!(ms6.is_good());
        assert_eq!(ms6.data_in.len(), 24);
        assert_eq!(ms6.data_in[0], 23);
        assert_eq!(ms6.data_in[2] & 0x10, 0x10);
        assert_eq!(ms6.data_in[2] & 0x80, 0);
        assert_eq!(ms6.data_in[4], 0x08);
        assert_eq!(ms6.data_in[5], 0x12);
        assert_eq!(ms6.data_in[6] & 0x01, 0); // WCE disabled

        let all = complete(&mut device, &backend, 0, 255, &cdb_mode_sense_6(0x3F, 255));
        assert!(all.is_good());
        assert_eq!(all.data_in.len(), 4 + 20 + 12 + 12);
        assert_eq!(all.data_in[0], (all.data_in.len() - 1) as u8);

        let ms10 = complete(&mut device, &backend, 0, 64, &cdb_mode_sense_10(0x0A, 64));
        assert!(ms10.is_good());
        assert_eq!(ms10.data_in.len(), 8 + 12);
        assert_eq!(
            u16::from_be_bytes([ms10.data_in[0], ms10.data_in[1]]) as usize,
            ms10.data_in.len() - 2
        );
        assert_eq!(ms10.data_in[3] & 0x10, 0x10);
        assert_eq!(ms10.data_in[8], 0x0A);
        assert_sense(
            &complete(&mut device, &backend, 0, 64, &cdb_mode_sense_6(0x09, 64)),
            (0x05, 0x24, 0x00),
        );
        assert_sense(
            &complete(&mut device, &backend, 0, 64, &cdb_mode_sense_10(0x09, 64)),
            (0x05, 0x24, 0x00),
        );

        // Mode select with zero parameter length is a no-op.
        assert!(complete(&mut device, &backend, 0, 0, &cdb_mode_select_6(0)).is_good());
        assert!(complete(&mut device, &backend, 0, 0, &cdb_mode_select_10(0)).is_good());
        // Nonzero length requests data-out and is consumed.
        let plan = need_data(&mut device, &backend, 0, 12, &cdb_mode_select_6(12));
        assert_eq!(plan.expected_len, 12);
        assert_eq!(plan.kind, DataOutKind::ModeSelect);
        let done = device.complete_data_out(&backend, plan, &[0_u8; 12], 12);
        assert!(done.is_good());
        let plan = need_data(&mut device, &backend, 0, 16, &cdb_mode_select_10(16));
        assert_eq!(plan.kind, DataOutKind::ModeSelect);
        assert!(device
            .complete_data_out(&backend, plan, &[0_u8; 16], 16)
            .is_good());
        // Parameter length larger than EDTL is invalid.
        assert_sense(
            &complete(&mut device, &backend, 0, 4, &cdb_mode_select_6(8)),
            (0x05, 0x24, 0x00),
        );

        assert!(complete(&mut device, &backend, 0, 0, &cdb_simple(0x1B)).is_good());
        assert!(complete(&mut device, &backend, 0, 0, &cdb_simple(0x1E)).is_good());
        assert_sense(
            &complete(&mut device, &backend, 5, 0, &cdb_simple(0x1B)),
            (0x05, 0x25, 0x00),
        );
    }

    #[test]
    fn unmap_parsing_chunking_and_errors() {
        let backend = MockBackend::new(large_geometry());
        let mut device = device_with_backend(&backend);

        // Two descriptors: a zero-length one is skipped, a long one is chunked.
        let body = build_unmap(&[(2, 1500), (0, 0), (1, 3)], None);
        let param_len = body.len() as u16;
        let plan = need_data(&mut device, &backend, 0, 4096, &cdb_unmap(0, param_len));
        assert_eq!(plan.expected_len, u32::from(param_len));
        assert_eq!(plan.kind, DataOutKind::Unmap);
        let done = device.complete_data_out(&backend, plan, &body, 4096);
        assert!(done.is_good());
        assert_eq!(backend.log().unmaps, vec![(2, 1024), (1026, 476), (1, 3)]);

        // Out of range descriptor => 05/21/00 and nothing unmapped.
        let before = backend.log().unmaps.len();
        let body = build_unmap(&[(0, 1), (2040, 10)], None);
        let plan = need_data(
            &mut device,
            &backend,
            0,
            4096,
            &cdb_unmap(0, body.len() as u16),
        );
        let failed = device.complete_data_out(&backend, plan, &body, 4096);
        assert_sense(&failed, (0x05, 0x21, 0x00));
        assert_eq!(backend.log().unmaps.len(), before);

        // Trailing bytes within the declared descriptor region that do not form
        // a whole 16-byte descriptor are ignored.
        let mut body = build_unmap(&[(3, 2)], Some(20));
        body.extend_from_slice(&[0xEE; 4]);
        let plan = need_data(
            &mut device,
            &backend,
            0,
            4096,
            &cdb_unmap(0, body.len() as u16),
        );
        let done = device.complete_data_out(&backend, plan, &body, 4096);
        assert!(done.is_good());
        assert_eq!(&backend.log().unmaps[before..], &[(3, 2)]);

        // Parameter length zero completes immediately without data-out.
        assert!(complete(&mut device, &backend, 0, 0, &cdb_unmap(0, 0)).is_good());
        // Unsupported flag bit.
        assert_sense(
            &complete(&mut device, &backend, 0, 0, &cdb_unmap(1, 0)),
            (0x05, 0x24, 0x00),
        );
        // Parameter length larger than EDTL.
        assert_sense(
            &complete(&mut device, &backend, 0, 8, &cdb_unmap(0, 24)),
            (0x05, 0x24, 0x00),
        );

        // Malformed UNMAP parameter lists.
        let malformed: Vec<Vec<u8>> = vec![
            vec![0_u8; 7],
            {
                let mut d = vec![0_u8; 8];
                d[0..2].copy_from_slice(&5_u16.to_be_bytes());
                d
            },
            {
                let mut d = vec![0_u8; 8];
                d[0..2].copy_from_slice(&40_u16.to_be_bytes());
                d
            },
            {
                let mut d = vec![0_u8; 24];
                d[0..2].copy_from_slice(&22_u16.to_be_bytes());
                d[2..4].copy_from_slice(&32_u16.to_be_bytes());
                d
            },
        ];
        for payload in malformed {
            let len = payload.len();
            let plan = need_data(&mut device, &backend, 0, 4096, &cdb_unmap(0, len as u16));
            let failed = device.complete_data_out(&backend, plan, &payload, 4096);
            assert_sense(&failed, (0x05, 0x24, 0x00));
        }

        // Read-only and trim-disallowed geometries.
        backend.set_geometry(Geometry {
            read_only: true,
            ..large_geometry()
        });
        assert_sense(
            &complete(&mut device, &backend, 0, 0, &cdb_unmap(0, 0)),
            (0x07, 0x27, 0x00),
        );
        backend.set_geometry(Geometry {
            trim_allowed: false,
            ..large_geometry()
        });
        assert_sense(
            &complete(&mut device, &backend, 0, 0, &cdb_unmap(0, 0)),
            (0x05, 0x20, 0x00),
        );
        backend.set_geometry(Geometry {
            connected: false,
            ..large_geometry()
        });
        assert_sense(
            &complete(&mut device, &backend, 0, 0, &cdb_unmap(0, 0)),
            (0x02, 0x04, 0x02),
        );
    }

    #[test]
    fn write_same_variants() {
        let backend = MockBackend::new(large_geometry());
        let mut device = device_with_backend(&backend);

        // Plain WRITE SAME(10): one block of data, replicated.
        let plan = need_data(&mut device, &backend, 0, 4096, &cdb_write_same_10(0, 5, 3));
        assert_eq!(plan.expected_len, 4096);
        assert_eq!(
            plan.kind,
            DataOutKind::WriteSamePattern { lba: 5, blocks: 3 }
        );
        let mut pattern = vec![0_u8; 4096];
        for (i, b) in pattern.iter_mut().enumerate() {
            *b = (i % 253) as u8;
        }
        let done = device.complete_data_out(&backend, plan, &pattern, 4096);
        assert!(done.is_good());
        let read = complete(&mut device, &backend, 0, 3 * 4096, &cdb_read_10(5, 3));
        assert!(read.is_good());
        assert_eq!(&read.data_in[..4096], pattern.as_slice());
        assert_eq!(&read.data_in[4096..8192], pattern.as_slice());
        assert_eq!(&read.data_in[8192..], pattern.as_slice());

        // Plain WRITE SAME(16) with zero blocks completes immediately.
        assert!(complete(&mut device, &backend, 0, 0, &cdb_write_same_16(0, 0, 0)).is_good());

        // UNMAP + NDOB executes immediately without data-out.
        let before = backend.log().unmaps.len();
        assert!(complete(
            &mut device,
            &backend,
            0,
            0,
            &cdb_write_same_16(0x09, 0, 1500)
        )
        .is_good());
        assert_eq!(&backend.log().unmaps[before..], &[(0, 1024), (1024, 476)]);

        // UNMAP without NDOB waits for one block then unmaps.
        let plan = need_data(
            &mut device,
            &backend,
            0,
            4096,
            &cdb_write_same_10(0x08, 2, 10),
        );
        assert_eq!(
            plan.kind,
            DataOutKind::WriteSameUnmap { lba: 2, blocks: 10 }
        );
        assert_eq!(plan.expected_len, 4096);
        let before = backend.log().unmaps.len();
        let done = device.complete_data_out(&backend, plan, &[0_u8; 4096], 4096);
        assert!(done.is_good());
        assert_eq!(&backend.log().unmaps[before..], &[(2, 10)]);

        // NDOB without UNMAP is invalid.
        assert_sense(
            &complete(&mut device, &backend, 0, 0, &cdb_write_same_10(0x01, 0, 1)),
            (0x05, 0x24, 0x00),
        );
        // Other reserved flag bits are invalid.
        assert_sense(
            &complete(&mut device, &backend, 0, 0, &cdb_write_same_10(0x02, 0, 1)),
            (0x05, 0x24, 0x00),
        );
        // Out-of-range blocks.
        assert_sense(
            &complete(&mut device, &backend, 0, 0, &cdb_write_same_10(0, 2047, 2)),
            (0x05, 0x21, 0x00),
        );
        // EDTL smaller than one block.
        assert_sense(
            &complete(&mut device, &backend, 0, 100, &cdb_write_same_10(0, 0, 1)),
            (0x05, 0x24, 0x00),
        );

        // UNMAP + NDOB with trim disabled: NDOB requires unmap support.
        backend.set_geometry(Geometry {
            trim_allowed: false,
            ..large_geometry()
        });
        assert_sense(
            &complete(&mut device, &backend, 0, 0, &cdb_write_same_10(0x09, 0, 1)),
            (0x05, 0x24, 0x00),
        );
        // UNMAP without NDOB falls back to pattern write when trim is disabled.
        let plan = need_data(
            &mut device,
            &backend,
            0,
            4096,
            &cdb_write_same_10(0x08, 0, 1),
        );
        assert_eq!(
            plan.kind,
            DataOutKind::WriteSamePattern { lba: 0, blocks: 1 }
        );
        assert!(device
            .complete_data_out(&backend, plan, &pattern, 4096)
            .is_good());

        // Read-only geometry.
        backend.set_geometry(Geometry {
            read_only: true,
            ..large_geometry()
        });
        assert_sense(
            &complete(&mut device, &backend, 0, 0, &cdb_write_same_10(0, 0, 1)),
            (0x07, 0x27, 0x00),
        );
    }

    #[test]
    fn verify_variants() {
        let backend = MockBackend::new(geometry());
        let mut device = device_with_backend(&backend);

        // BYTCHK=0 reads and discards the range.
        let before = backend.log().reads.len();
        let ok = complete(&mut device, &backend, 0, 0, &cdb_verify_10(0, 1, 3));
        assert!(ok.is_good());
        assert_eq!(&backend.log().reads[before..], &[(1, 3)]);

        // Zero blocks completes immediately.
        assert!(complete(&mut device, &backend, 0, 0, &cdb_verify_16(0, 0, 0)).is_good());

        // Byte check with matching data.
        let expected = complete(&mut device, &backend, 0, 8192, &cdb_read_10(2, 2)).data_in;
        let plan = need_data(&mut device, &backend, 0, 8192, &cdb_verify_10(0x02, 2, 2));
        assert_eq!(plan.kind, DataOutKind::VerifyCompare { lba: 2, blocks: 2 });
        assert_eq!(plan.expected_len, 8192);
        let done = device.complete_data_out(&backend, plan, &expected, 8192);
        assert!(done.is_good());

        // Byte check with mismatching data => MISCOMPARE.
        let mut mismatched = expected.clone();
        mismatched[5000] ^= 0xFF;
        let plan = need_data(&mut device, &backend, 0, 8192, &cdb_verify_16(0x02, 2, 2));
        let failed = device.complete_data_out(&backend, plan, &mismatched, 8192);
        assert_sense(&failed, (0x0E, 0x1D, 0x00));

        // Backend read failure during byte check maps to medium error.
        let plan = need_data(&mut device, &backend, 0, 4096, &cdb_verify_10(0x02, 0, 1));
        backend.set_fail(BackendError::MediumError);
        let failed = device.complete_data_out(&backend, plan, &[0_u8; 4096], 4096);
        assert_sense(&failed, (0x03, 0x11, 0x00));

        // BYTCHK data longer than EDTL.
        assert_sense(
            &complete(&mut device, &backend, 0, 4096, &cdb_verify_10(0x02, 0, 2)),
            (0x05, 0x24, 0x00),
        );
        // Unsupported flag bits.
        assert_sense(
            &complete(&mut device, &backend, 0, 0, &cdb_verify_10(0x01, 0, 1)),
            (0x05, 0x24, 0x00),
        );
        // Out-of-range blocks.
        assert_sense(
            &complete(&mut device, &backend, 0, 0, &cdb_verify_16(0, 16, 1)),
            (0x05, 0x21, 0x00),
        );
        // Disconnected.
        backend.set_geometry(Geometry {
            connected: false,
            ..geometry()
        });
        assert_sense(
            &complete(&mut device, &backend, 0, 0, &cdb_verify_10(0, 0, 1)),
            (0x02, 0x04, 0x02),
        );
    }

    #[test]
    fn sense_fixed_format_layout() {
        let fixed = Sense::new(0x05, 0x24, 0x00).fixed();
        assert_eq!(fixed.len(), 18);
        assert_eq!(fixed[0], 0x70);
        assert_eq!(fixed[2], 0x05);
        assert_eq!(fixed[7], 0x0A);
        assert_eq!(fixed[12], 0x24);
        assert_eq!(fixed[13], 0x00);
        assert_eq!(fixed[1], 0);
        assert_eq!(fixed[17], 0);
        assert_eq!(BackendError::Busy.to_string(), "backend is busy");
        assert!(std::error::Error::source(&BackendError::Busy).is_none());
    }
}
