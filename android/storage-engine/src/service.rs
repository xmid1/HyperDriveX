use hdp::session::{ResponsePayload, ServerRequest};
use hdp::{
    codes, BlockDeallocateResponse, BlockReadResponse, BlockWriteResponse, Capacity,
    DeviceInfoResponse, FlushResponse, RecoveryStatus, RECOVERY_STATE_CLEAN,
    RECOVERY_STATE_COMPLETE, STATUS_OK, WRITE_FLAG_FUA,
};

use crate::error::StoreError;
use crate::store::{Durability, RecoveryReport, Store, BLOCK_SIZE};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorageDeviceInfo {
    pub vendor: String,
    pub model: String,
    pub serial: String,
    pub firmware: String,
    pub max_request_blocks: u32,
    pub capabilities: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StoragePolicy {
    pub read_only: bool,
    pub allow_trim: bool,
}

impl Default for StoragePolicy {
    fn default() -> Self {
        Self {
            read_only: false,
            allow_trim: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorageErrorReply {
    pub code: u32,
    pub retry_after_ms: u32,
    pub message: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StorageReply {
    Response(ResponsePayload),
    Error(StorageErrorReply),
}

#[derive(Debug)]
pub struct StorageService {
    store: Store,
    recovery_report: RecoveryReport,
    device_info: StorageDeviceInfo,
    policy: StoragePolicy,
}

impl StorageService {
    pub fn new(
        store: Store,
        recovery_report: RecoveryReport,
        device_info: StorageDeviceInfo,
        policy: StoragePolicy,
    ) -> Result<Self, StoreError> {
        if policy.read_only && policy.allow_trim {
            return Err(StoreError::InvalidRequest(
                "a read-only store cannot allow TRIM",
            ));
        }
        let service = Self {
            store,
            recovery_report,
            device_info,
            policy,
        };
        service
            .device_info_response()
            .encode()
            .map_err(|_| StoreError::InvalidRequest("invalid storage device info"))?;
        Ok(service)
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn store_mut(&mut self) -> &mut Store {
        &mut self.store
    }

    pub fn device_info(&self) -> &StorageDeviceInfo {
        &self.device_info
    }

    pub fn policy(&self) -> StoragePolicy {
        self.policy
    }

    pub fn recovery_report(&self) -> &RecoveryReport {
        &self.recovery_report
    }

    pub fn handle_request(&mut self, request: &ServerRequest) -> StorageReply {
        match request {
            ServerRequest::DeviceInfo => {
                StorageReply::Response(ResponsePayload::DeviceInfo(self.device_info_response()))
            }
            ServerRequest::GetCapacity => {
                StorageReply::Response(ResponsePayload::Capacity(Capacity {
                    total_blocks: self.store.capacity_blocks(),
                    allocated_blocks: self.store.allocated_blocks(),
                    block_size: BLOCK_SIZE as u32,
                    max_request_blocks: self.device_info.max_request_blocks,
                    capabilities: self.device_info.capabilities,
                }))
            }
            ServerRequest::BlockRead(read) => self.read(read.lba, read.block_count),
            ServerRequest::BlockWrite(write) => {
                self.write(write.lba, write.block_count, write.flags, &write.data)
            }
            ServerRequest::BlockDeallocate(deallocate) => {
                self.deallocate(deallocate.lba, deallocate.block_count)
            }
            ServerRequest::Flush(flush) => self.flush(flush.transaction_id),
            ServerRequest::RecoveryQuery => {
                StorageReply::Response(ResponsePayload::RecoveryStatus(self.recovery_status()))
            }
        }
    }

    fn device_info_response(&self) -> DeviceInfoResponse {
        DeviceInfoResponse {
            info_version: 1,
            block_size: BLOCK_SIZE as u32,
            total_blocks: self.store.capacity_blocks(),
            max_request_blocks: self.device_info.max_request_blocks,
            capabilities: self.device_info.capabilities,
            read_only: self.policy.read_only,
            vendor: self.device_info.vendor.clone(),
            model: self.device_info.model.clone(),
            serial: self.device_info.serial.clone(),
            firmware: self.device_info.firmware.clone(),
        }
    }

    fn read(&self, lba: u64, block_count: u32) -> StorageReply {
        if let Err(reply) = self.validate_range(lba, u64::from(block_count)) {
            return reply;
        }
        match self.store.read_blocks(lba, block_count) {
            Ok(data) => StorageReply::Response(ResponsePayload::BlockRead(BlockReadResponse {
                lba,
                block_count,
                status: STATUS_OK,
                data,
            })),
            Err(error) => Self::error_reply(error),
        }
    }

    fn write(&mut self, lba: u64, block_count: u32, flags: u32, data: &[u8]) -> StorageReply {
        if self.policy.read_only {
            return Self::failure(codes::READ_ONLY, "store is read-only");
        }
        if let Err(reply) = self.validate_range(lba, u64::from(block_count)) {
            return reply;
        }
        let expected = match u64::from(block_count).checked_mul(BLOCK_SIZE as u64) {
            Some(value) => value,
            None => return Self::failure(codes::INVALID_REQUEST, "write length overflow"),
        };
        if expected != data.len() as u64 {
            return Self::failure(
                codes::MALFORMED_PAYLOAD,
                "write data length does not match block count",
            );
        }
        let durability = if flags & WRITE_FLAG_FUA != 0 {
            Durability::Data
        } else {
            Durability::Journal
        };
        match self.store.write_blocks(lba, data, durability) {
            Ok(sequence) => {
                StorageReply::Response(ResponsePayload::BlockWrite(BlockWriteResponse {
                    lba,
                    block_count,
                    status: STATUS_OK,
                    journal_sequence: sequence,
                }))
            }
            Err(error) => Self::error_reply(error),
        }
    }

    fn deallocate(&mut self, lba: u64, block_count: u64) -> StorageReply {
        if self.policy.read_only {
            return Self::failure(codes::READ_ONLY, "store is read-only");
        }
        if !self.policy.allow_trim {
            return Self::failure(codes::FORBIDDEN, "TRIM is disabled for this store");
        }
        if let Err(reply) = self.validate_range(lba, block_count) {
            return reply;
        }
        let mut next_lba = lba;
        let mut remaining = block_count;
        while remaining > 0 {
            let chunk = remaining.min(u64::from(u32::MAX)) as u32;
            if let Err(error) = self.store.trim_blocks(next_lba, chunk) {
                return Self::error_reply(error);
            }
            next_lba += u64::from(chunk);
            remaining -= u64::from(chunk);
        }
        StorageReply::Response(ResponsePayload::BlockDeallocate(BlockDeallocateResponse {
            lba,
            block_count,
            status: STATUS_OK,
        }))
    }

    fn flush(&mut self, transaction_id: u64) -> StorageReply {
        match self.store.flush() {
            Ok(committed_sequence) => {
                StorageReply::Response(ResponsePayload::Flush(FlushResponse {
                    transaction_id,
                    status: STATUS_OK,
                    committed_sequence,
                }))
            }
            Err(error) => Self::error_reply(error),
        }
    }

    fn recovery_status(&self) -> RecoveryStatus {
        let recovered = self.recovery_report.recovered_transactions;
        let state = if recovered == 0 && !self.recovery_report.journal_tail_discarded {
            RECOVERY_STATE_CLEAN
        } else {
            RECOVERY_STATE_COMPLETE
        };
        RecoveryStatus {
            state,
            journal_entries: recovered.min(u64::from(u32::MAX)) as u32,
            last_committed_sequence: self.store.last_committed_sequence(),
            replay_start_lba: 0,
            replay_block_count: 0,
        }
    }

    fn validate_range(&self, lba: u64, count: u64) -> Result<(), StorageReply> {
        let end = lba
            .checked_add(count)
            .ok_or_else(|| Self::failure(codes::OUT_OF_RANGE, "block range overflows"))?;
        if count == 0 || end > self.store.capacity_blocks() {
            return Err(Self::failure(
                codes::OUT_OF_RANGE,
                "block range exceeds store capacity",
            ));
        }
        Ok(())
    }

    fn failure(code: u32, message: &'static str) -> StorageReply {
        StorageReply::Error(StorageErrorReply {
            code,
            retry_after_ms: 0,
            message,
        })
    }

    fn error_reply(error: StoreError) -> StorageReply {
        let (code, retry_after_ms, message) = match error {
            StoreError::Io(_) => (codes::IO_ERROR, 0, "block store I/O failed"),
            StoreError::Locked => (codes::BUSY, 1_000, "block store is busy"),
            StoreError::UnsupportedVersion(_) => {
                (codes::INTERNAL, 0, "unsupported block store format")
            }
            StoreError::Corrupt(_) => (codes::INTEGRITY_ERROR, 0, "block store integrity failure"),
            StoreError::InvalidGeometry(_) => (codes::INTERNAL, 0, "invalid block store geometry"),
            StoreError::InvalidRequest(_) => (codes::INVALID_REQUEST, 0, "invalid block request"),
            StoreError::CapacityExceeded => {
                (codes::CAPACITY_EXCEEDED, 0, "store capacity is exceeded")
            }
            StoreError::JournalFull => (codes::JOURNAL_FULL, 0, "block store journal is full"),
            StoreError::TransactionTooLarge { .. } => (
                codes::JOURNAL_FULL,
                0,
                "block transaction exceeds journal capacity",
            ),
            StoreError::MetadataFull { .. } => (
                codes::CAPACITY_EXCEEDED,
                0,
                "block store metadata capacity is exhausted",
            ),
            StoreError::OutOfPhysicalSpace => (
                codes::CAPACITY_EXCEEDED,
                0,
                "no free physical blocks remain",
            ),
            StoreError::ArithmeticOverflow => {
                (codes::INTERNAL, 0, "block store arithmetic overflow")
            }
            StoreError::Encryption(_)
            | StoreError::WrongKey
            | StoreError::NotEncrypted
            | StoreError::Encrypted
            | StoreError::RollbackDetected
            | StoreError::AnchorMismatch => (
                codes::INTEGRITY_ERROR,
                0,
                "block store encryption, key, or rollback verification failed",
            ),
        };
        StorageReply::Error(StorageErrorReply {
            code,
            retry_after_ms,
            message,
        })
    }
}
