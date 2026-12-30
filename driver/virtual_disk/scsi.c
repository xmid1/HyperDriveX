/*
 * HyperDrive X Storport virtual miniport - SCSI command processing.
 *
 * HwStartIo runs at IRQL <= DISPATCH_LEVEL. Commands that only need the
 * cached geometry complete synchronously. READ, WRITE, SYNCHRONIZE CACHE and
 * UNMAP are queued as device-owned ABI request packets and completed later by
 * HDX_CMD_COMPLETE_REQUEST from the service thread (service.c).
 */
#include "hyperdrive_vmd.h"

#define HDX_FIXED_SENSE_LENGTH 18u
#define HDX_INQUIRY_STANDARD_LENGTH 36u
#define HDX_MODE_SENSE_PAGE_LENGTH 0x14u
#define HDX_UNMAP_DESCRIPTOR_SIZE 16u
#define HDX_VPD_BLOCK_LIMITS_LENGTH 64u
#define HDX_VPD_LOGICAL_BLOCK_PROVISIONING 0xB2u
#define HDX_VPD_LBP_LENGTH 8u
#define HDX_VPD_LBP_LBPU 0x80u
#define HDX_VPD_LBP_LBPRZ 0x04u
#define HDX_VPD_LBP_PROVISIONING_THIN 0x02u
#define HDX_READ_CAPACITY10_LENGTH 8u
#define HDX_READ_CAPACITY16_LENGTH 32u
#define HDX_REPORT_LUNS_LENGTH 16u
#define HDX_SCSI_CDB_MAX 16u

typedef struct _HDX_DEVICE_SNAPSHOT {
    BOOLEAN Configured;
    BOOLEAN ReadOnly;
    UCHAR SerialLength;
    ULONGLONG CapacityBlocks;
    ULONG BlockSize;
    UCHAR Vendor[16];
    UCHAR Product[32];
    UCHAR Serial[32];
} HDX_DEVICE_SNAPSHOT, *PHDX_DEVICE_SNAPSHOT;

/* ------------------------------------------------------------------------- */
/* Small helpers                                                             */
/* ------------------------------------------------------------------------- */

static VOID HdxCopy(PVOID Destination, const VOID *Source, ULONG Length)
{
    RtlCopyMemory(Destination, Source, (SIZE_T)Length);
}

static VOID HdxZero(PVOID Destination, ULONG Length)
{
    RtlZeroMemory(Destination, (SIZE_T)Length);
}

static USHORT HdxReadBe16(const UCHAR *Value)
{
    return (USHORT)(((USHORT)Value[0] << 8) | (USHORT)Value[1]);
}

static ULONG HdxReadBe32(const UCHAR *Value)
{
    return ((ULONG)Value[0] << 24) | ((ULONG)Value[1] << 16) |
        ((ULONG)Value[2] << 8) | (ULONG)Value[3];
}

static ULONGLONG HdxReadBe64(const UCHAR *Value)
{
    ULONGLONG high = (ULONGLONG)HdxReadBe32(Value);
    ULONGLONG low = (ULONGLONG)HdxReadBe32(Value + 4);

    return (high << 32) | low;
}

static VOID HdxWriteBe16(UCHAR *Destination, USHORT Value)
{
    Destination[0] = (UCHAR)((Value >> 8) & 0xFFu);
    Destination[1] = (UCHAR)(Value & 0xFFu);
}

static VOID HdxWriteBe32(UCHAR *Destination, ULONG Value)
{
    Destination[0] = (UCHAR)((Value >> 24) & 0xFFu);
    Destination[1] = (UCHAR)((Value >> 16) & 0xFFu);
    Destination[2] = (UCHAR)((Value >> 8) & 0xFFu);
    Destination[3] = (UCHAR)(Value & 0xFFu);
}

static VOID HdxWriteBe64(UCHAR *Destination, ULONGLONG Value)
{
    HdxWriteBe32(Destination, (ULONG)(Value >> 32));
    HdxWriteBe32(Destination + 4, (ULONG)(Value & 0xFFFFFFFFu));
}

/* ------------------------------------------------------------------------- */
/* SRB completion helpers                                                    */
/* ------------------------------------------------------------------------- */

static VOID HdxCompleteStatus(PHDX_ADAPTER_EXTENSION Ext, PSCSI_REQUEST_BLOCK Srb, UCHAR SrbStatus)
{
    if (SrbStatus != SRB_STATUS_SUCCESS) {
        Srb->DataTransferLength = 0;
    }
    Srb->SrbStatus = SrbStatus;
    StorPortNotification(RequestComplete, Ext, Srb);
}

static VOID HdxCompleteGood(PHDX_ADAPTER_EXTENSION Ext, PSCSI_REQUEST_BLOCK Srb)
{
    Srb->ScsiStatus = SCSISTAT_GOOD;
    Srb->SrbStatus = SRB_STATUS_SUCCESS;
    StorPortNotification(RequestComplete, Ext, Srb);
}

VOID HdxFailSrb(
    PHDX_ADAPTER_EXTENSION Ext,
    PSCSI_REQUEST_BLOCK Srb,
    UCHAR SenseKey,
    UCHAR Asc,
    UCHAR Ascq)
{
    UCHAR *sense;
    ULONG index;

    Srb->ScsiStatus = SCSISTAT_CHECK_CONDITION;
    if (Srb->SenseInfoBuffer != NULL &&
        Srb->SenseInfoBufferLength >= HDX_FIXED_SENSE_LENGTH &&
        (Srb->SrbFlags & SRB_FLAGS_DISABLE_AUTOSENSE) == 0) {
        sense = (UCHAR *)Srb->SenseInfoBuffer;
        for (index = 0; index < (ULONG)Srb->SenseInfoBufferLength; index++) {
            sense[index] = 0;
        }
        sense[0] = SCSI_SENSE_ERRORCODE_FIXED_CURRENT;
        sense[2] = (UCHAR)(SenseKey & 0x0Fu);
        sense[7] = 10;
        sense[12] = Asc;
        sense[13] = Ascq;
        Srb->SrbStatus = (UCHAR)(SRB_STATUS_ERROR | SRB_STATUS_AUTOSENSE_VALID);
    } else {
        Srb->SrbStatus = SRB_STATUS_ERROR;
    }
    Srb->DataTransferLength = 0;
    StorPortNotification(RequestComplete, Ext, Srb);
}

static PVOID HdxSrbDataAddress(PHDX_ADAPTER_EXTENSION Ext, PSCSI_REQUEST_BLOCK Srb)
{
    PVOID address = NULL;

    if (Srb->DataBuffer == NULL) {
        return NULL;
    }
    if (StorPortGetSystemAddress(Ext, Srb, &address) != STOR_STATUS_SUCCESS) {
        return NULL;
    }
    return address;
}

/*
 * Completes a data-in command. The response is clipped to the SCSI allocation
 * length and to the SRB data transfer length, and DataTransferLength reports
 * the number of bytes actually copied.
 */
static VOID HdxCompleteDataIn(
    PHDX_ADAPTER_EXTENSION Ext,
    PSCSI_REQUEST_BLOCK Srb,
    const UCHAR *Data,
    ULONG DataLength,
    ULONG AllocationLength)
{
    ULONG copy_length;
    PVOID address;

    if (AllocationLength < DataLength) {
        DataLength = AllocationLength;
    }
    copy_length = DataLength;
    if (copy_length > Srb->DataTransferLength) {
        copy_length = Srb->DataTransferLength;
    }
    if (copy_length > 0) {
        address = HdxSrbDataAddress(Ext, Srb);
        if (address == NULL) {
            HdxFailSrb(
                Ext,
                Srb,
                SCSI_SENSE_HARDWARE_ERROR,
                SCSI_ADSENSE_INTERNAL_TARGET_FAILURE,
                0x00);
            return;
        }
        HdxCopy(address, Data, copy_length);
    }
    Srb->DataTransferLength = copy_length;
    Srb->ScsiStatus = SCSISTAT_GOOD;
    Srb->SrbStatus = SRB_STATUS_SUCCESS;
    StorPortNotification(RequestComplete, Ext, Srb);
}

static BOOLEAN HdxRequireCdb(PHDX_ADAPTER_EXTENSION Ext, PSCSI_REQUEST_BLOCK Srb, UCHAR MinimumLength)
{
    if (Srb->CdbLength < MinimumLength) {
        HdxFailSrb(Ext, Srb, SCSI_SENSE_ILLEGAL_REQUEST, SCSI_ADSENSE_INVALID_CDB, 0x00);
        return FALSE;
    }
    return TRUE;
}

/* ------------------------------------------------------------------------- */
/* Device state snapshot and pending request queue                           */
/* ------------------------------------------------------------------------- */

static VOID HdxSnapshotDevice(PHDX_ADAPTER_EXTENSION Ext, PHDX_DEVICE_SNAPSHOT Snapshot)
{
    KIRQL irql;

    KeAcquireSpinLock(&Ext->Lock, &irql);
    Snapshot->Configured = Ext->Configured;
    Snapshot->ReadOnly = Ext->ReadOnly;
    Snapshot->SerialLength = Ext->SerialLength;
    Snapshot->CapacityBlocks = Ext->CapacityBlocks;
    Snapshot->BlockSize = Ext->BlockSize;
    HdxCopy(Snapshot->Vendor, Ext->Vendor, (ULONG)sizeof(Snapshot->Vendor));
    HdxCopy(Snapshot->Product, Ext->Product, (ULONG)sizeof(Snapshot->Product));
    HdxCopy(Snapshot->Serial, Ext->Serial, (ULONG)sizeof(Snapshot->Serial));
    KeReleaseSpinLock(&Ext->Lock, irql);
}

static BOOLEAN HdxRangeValid(const HDX_DEVICE_SNAPSHOT *Device, ULONGLONG Lba, ULONGLONG Blocks)
{
    if (Blocks == 0 || Lba > Device->CapacityBlocks) {
        return FALSE;
    }
    if (Blocks > Device->CapacityBlocks - Lba) {
        return FALSE;
    }
    return TRUE;
}

static BOOLEAN HdxRequestIdActiveLocked(PHDX_ADAPTER_EXTENSION Ext, ULONG RequestId)
{
    ULONG index;

    for (index = 0; index < HDX_DRIVER_QUEUE_DEPTH; index++) {
        if (Ext->Queue[index].State != HDX_SLOT_EMPTY &&
            Ext->Queue[index].RequestId == RequestId) {
            return TRUE;
        }
    }
    return FALSE;
}

static ULONG HdxNextRequestIdLocked(PHDX_ADAPTER_EXTENSION Ext)
{
    ULONG attempt;
    ULONG candidate;

    candidate = Ext->NextRequestId;
    for (attempt = 0; attempt <= HDX_DRIVER_QUEUE_DEPTH; attempt++) {
        candidate++;
        if (candidate == 0) {
            candidate = 1;
        }
        if (!HdxRequestIdActiveLocked(Ext, candidate)) {
            Ext->NextRequestId = candidate;
            return candidate;
        }
    }
    return 0;
}

/* Caller holds Ext->Lock. */
ULONG HdxCountActiveLocked(PHDX_ADAPTER_EXTENSION Ext)
{
    ULONG index;
    ULONG count;

    count = 0;
    for (index = 0; index < HDX_DRIVER_QUEUE_DEPTH; index++) {
        if (Ext->Queue[index].State != HDX_SLOT_EMPTY) {
            count++;
        }
    }
    return count;
}

VOID HdxRecordCompletion(PHDX_ADAPTER_EXTENSION Ext, BOOLEAN Failed)
{
    KIRQL irql;

    KeAcquireSpinLock(&Ext->Lock, &irql);
    Ext->CompletedRequests++;
    if (Failed) {
        Ext->FailedRequests++;
    }
    KeReleaseSpinLock(&Ext->Lock, irql);
}

/*
 * Queues one SCSI request in the bounded FIFO slot table. The request packet
 * is built later by HDX_CMD_GET_PENDING_REQUEST (service.c), so write data is
 * not copied here. DataLength is the expected transfer size for READ/WRITE
 * and 0 for FLUSH/UNMAP. Returns SRB_STATUS_PENDING when queued or an SRB
 * status to complete the SRB with (for example SRB_STATUS_BUSY when full).
 */
static UCHAR HdxQueuePending(
    PHDX_ADAPTER_EXTENSION Ext,
    PSCSI_REQUEST_BLOCK Srb,
    UCHAR Opcode,
    ULONG Flags,
    ULONGLONG Lba,
    ULONG BlockCount,
    ULONG DataLength)
{
    KIRQL irql;
    ULONG index;
    ULONG request_id;
    PHDX_QUEUE_SLOT slot;
    PHDX_QUEUE_SLOT found;

    KeAcquireSpinLock(&Ext->Lock, &irql);
    if (Ext->Stopping != 0) {
        KeReleaseSpinLock(&Ext->Lock, irql);
        return SRB_STATUS_NO_DEVICE;
    }
    if (Ext->RequestBuffer == NULL) {
        KeReleaseSpinLock(&Ext->Lock, irql);
        return SRB_STATUS_NO_DEVICE;
    }
    found = NULL;
    for (index = 0; index < HDX_DRIVER_QUEUE_DEPTH; index++) {
        if (Ext->Queue[index].State == HDX_SLOT_EMPTY) {
            found = &Ext->Queue[index];
            break;
        }
    }
    if (found == NULL) {
        KeReleaseSpinLock(&Ext->Lock, irql);
        return SRB_STATUS_BUSY;
    }
    request_id = HdxNextRequestIdLocked(Ext);
    if (request_id == 0) {
        KeReleaseSpinLock(&Ext->Lock, irql);
        return SRB_STATUS_BUSY;
    }
    Ext->NextQueueOrder++;
    if (Ext->NextQueueOrder == 0) {
        Ext->NextQueueOrder = 1;
    }
    slot = found;
    HdxZero(slot, (ULONG)sizeof(*slot));
    slot->State = HDX_SLOT_QUEUED;
    slot->Opcode = Opcode;
    slot->RequestId = request_id;
    slot->Flags = Flags;
    slot->BlockCount = BlockCount;
    slot->PayloadLength = Opcode == HDX_OP_WRITE ? DataLength : 0u;
    slot->ExpectedReadLength = Opcode == HDX_OP_READ ? DataLength : 0u;
    slot->Lba = Lba;
    slot->QueueOrder = Ext->NextQueueOrder;
    slot->Srb = Srb;
    KeReleaseSpinLock(&Ext->Lock, irql);
    return SRB_STATUS_PENDING;
}

/*
 * Cancels slots matching Target (NULL = all). Queued and Delivered slots are
 * removed and their SRBs completed outside the spin lock, one at a time. A
 * Delivering slot cannot be withdrawn here; it is flagged CancelPending and
 * HDX_CMD_GET_PENDING_REQUEST completes its SRB with SrbStatus and returns no
 * packet. Returns TRUE when a matching slot was found in any state.
 */
static BOOLEAN HdxCancelSlots(
    PHDX_ADAPTER_EXTENSION Ext,
    PSCSI_REQUEST_BLOCK Target,
    UCHAR SrbStatus)
{
    PSCSI_REQUEST_BLOCK srb;
    PHDX_QUEUE_SLOT slot;
    KIRQL irql;
    ULONG index;
    BOOLEAN found;

    found = FALSE;
    for (;;) {
        srb = NULL;
        KeAcquireSpinLock(&Ext->Lock, &irql);
        for (index = 0; index < HDX_DRIVER_QUEUE_DEPTH; index++) {
            slot = &Ext->Queue[index];
            if (slot->State == HDX_SLOT_EMPTY) {
                continue;
            }
            if (Target != NULL && slot->Srb != Target) {
                continue;
            }
            found = TRUE;
            if (slot->State == HDX_SLOT_DELIVERING) {
                if (!slot->CancelPending) {
                    slot->CancelPending = 1;
                    slot->CancelStatus = SrbStatus;
                }
            } else {
                srb = slot->Srb;
                HdxZero(slot, (ULONG)sizeof(*slot));
                break;
            }
        }
        KeReleaseSpinLock(&Ext->Lock, irql);
        if (srb == NULL) {
            break;
        }
        HdxRecordCompletion(Ext, TRUE);
        srb->DataTransferLength = 0;
        srb->SrbStatus = SrbStatus;
        StorPortNotification(RequestComplete, Ext, srb);
    }
    return found;
}

/*
 * Cancels all queued, delivered, and in-delivery requests, counting each as
 * failed, and completes their SRBs outside the spin lock with SrbStatus.
 */
VOID HdxCancelPending(PHDX_ADAPTER_EXTENSION Ext, UCHAR SrbStatus)
{
    (VOID)HdxCancelSlots(Ext, NULL, SrbStatus);
}

/*
 * Aborts Target with SRB_STATUS_ABORTED when it is queued, delivered, or
 * being delivered. Returns TRUE when the request was found.
 */
static BOOLEAN HdxAbortPending(PHDX_ADAPTER_EXTENSION Ext, PSCSI_REQUEST_BLOCK Target)
{
    if (Target == NULL) {
        return FALSE;
    }
    return HdxCancelSlots(Ext, Target, SRB_STATUS_ABORTED);
}

/* ------------------------------------------------------------------------- */
/* SCSI command handlers                                                     */
/* ------------------------------------------------------------------------- */

static VOID HdxScsiTestUnitReady(
    PHDX_ADAPTER_EXTENSION Ext,
    PSCSI_REQUEST_BLOCK Srb,
    const HDX_DEVICE_SNAPSHOT *Device)
{
    if (!HdxRequireCdb(Ext, Srb, 6)) {
        return;
    }
    if (!Device->Configured) {
        HdxFailSrb(Ext, Srb, SCSI_SENSE_NOT_READY, SCSI_ADSENSE_NO_MEDIA_IN_DEVICE, 0x00);
        return;
    }
    Srb->DataTransferLength = 0;
    HdxCompleteGood(Ext, Srb);
}

static VOID HdxScsiRequestSense(PHDX_ADAPTER_EXTENSION Ext, PSCSI_REQUEST_BLOCK Srb)
{
    UCHAR sense[HDX_FIXED_SENSE_LENGTH];

    if (!HdxRequireCdb(Ext, Srb, 6)) {
        return;
    }
    HdxZero(sense, (ULONG)sizeof(sense));
    sense[0] = SCSI_SENSE_ERRORCODE_FIXED_CURRENT;
    sense[7] = 10;
    HdxCompleteDataIn(Ext, Srb, sense, (ULONG)sizeof(sense), (ULONG)Srb->Cdb[4]);
}

static VOID HdxScsiInquiry(
    PHDX_ADAPTER_EXTENSION Ext,
    PSCSI_REQUEST_BLOCK Srb,
    const HDX_DEVICE_SNAPSHOT *Device)
{
    UCHAR *cdb = Srb->Cdb;
    UCHAR response[HDX_VPD_BLOCK_LIMITS_LENGTH];
    ULONG length = 0;
    ULONG allocation;
    BOOLEAN evpd;

    if (!HdxRequireCdb(Ext, Srb, 6)) {
        return;
    }
    evpd = (cdb[1] & CDB_INQUIRY_EVPD) != 0;
    allocation = (ULONG)HdxReadBe16(cdb + 3);
    HdxZero(response, (ULONG)sizeof(response));

    if (evpd) {
        switch (cdb[2]) {
        case VPD_SUPPORTED_PAGES:
            response[0] = 0x00;
            response[1] = (UCHAR)VPD_SUPPORTED_PAGES;
            HdxWriteBe16(response + 2, 4);
            response[4] = (UCHAR)VPD_SUPPORTED_PAGES;
            response[5] = (UCHAR)VPD_SERIAL_NUMBER;
            response[6] = (UCHAR)VPD_BLOCK_LIMITS;
            response[7] = (UCHAR)HDX_VPD_LOGICAL_BLOCK_PROVISIONING;
            length = 8;
            break;

        case VPD_SERIAL_NUMBER:
        {
            ULONG serial_length = (ULONG)Device->SerialLength;

            if (serial_length > (ULONG)sizeof(Device->Serial)) {
                serial_length = (ULONG)sizeof(Device->Serial);
            }
            response[0] = 0x00;
            response[1] = (UCHAR)VPD_SERIAL_NUMBER;
            HdxWriteBe16(response + 2, (USHORT)serial_length);
            if (serial_length > 0) {
                HdxCopy(response + 4, Device->Serial, serial_length);
            }
            length = 4u + serial_length;
            break;
        }

        case VPD_BLOCK_LIMITS:
            response[0] = 0x00;
            response[1] = (UCHAR)VPD_BLOCK_LIMITS;
            HdxWriteBe16(response + 2, 0x003Cu);
            /* Maximum transfer length in logical blocks. */
            HdxWriteBe32(response + 8, HDX_MAX_REQUEST_BLOCKS);
            /* Maximum unmap LBA count. */
            HdxWriteBe32(response + 20, HDX_MAX_REQUEST_BLOCKS);
            /* Maximum unmap block descriptor count. */
            HdxWriteBe32(response + 24, 1u);
            length = HDX_VPD_BLOCK_LIMITS_LENGTH;
            break;

        case HDX_VPD_LOGICAL_BLOCK_PROVISIONING:
            /* SBC logical block provisioning: UNMAP plus zero-read trim. */
            response[0] = 0x00;
            response[1] = (UCHAR)HDX_VPD_LOGICAL_BLOCK_PROVISIONING;
            HdxWriteBe16(response + 2, 0x0004u);
            response[4] = 0x00; /* threshold exponent */
            response[5] = (UCHAR)(HDX_VPD_LBP_LBPU | HDX_VPD_LBP_LBPRZ);
            response[6] = (UCHAR)HDX_VPD_LBP_PROVISIONING_THIN;
            response[7] = 0x00;
            length = HDX_VPD_LBP_LENGTH;
            break;

        default:
            HdxFailSrb(Ext, Srb, SCSI_SENSE_ILLEGAL_REQUEST, SCSI_ADSENSE_INVALID_CDB, 0x00);
            return;
        }
    } else {
        if (cdb[2] != 0) {
            HdxFailSrb(Ext, Srb, SCSI_SENSE_ILLEGAL_REQUEST, SCSI_ADSENSE_INVALID_CDB, 0x00);
            return;
        }
        response[0] = 0x00; /* direct-access block device */
        response[1] = 0x00; /* non-removable */
        response[2] = 0x05; /* SPC-3 */
        response[3] = 0x02; /* response data format */
        response[4] = (UCHAR)(HDX_INQUIRY_STANDARD_LENGTH - 5u);
        HdxCopy(response + 8, Device->Vendor, 8);
        HdxCopy(response + 16, Device->Product, 16);
        HdxCopy(response + 32, "0.20", 4);
        length = HDX_INQUIRY_STANDARD_LENGTH;
    }
    HdxCompleteDataIn(Ext, Srb, response, length, allocation);
}

static VOID HdxScsiReadCapacity10(
    PHDX_ADAPTER_EXTENSION Ext,
    PSCSI_REQUEST_BLOCK Srb,
    const HDX_DEVICE_SNAPSHOT *Device)
{
    UCHAR response[HDX_READ_CAPACITY10_LENGTH];
    ULONGLONG last_lba = 0;

    if (!HdxRequireCdb(Ext, Srb, 10)) {
        return;
    }
    if (Device->CapacityBlocks > 0) {
        last_lba = Device->CapacityBlocks - 1u;
        if (last_lba > 0xFFFFFFFFULL) {
            last_lba = 0xFFFFFFFFULL;
        }
    }
    HdxZero(response, (ULONG)sizeof(response));
    HdxWriteBe32(response, (ULONG)last_lba);
    HdxWriteBe32(response + 4, Device->BlockSize);
    HdxCompleteDataIn(Ext, Srb, response, (ULONG)sizeof(response), (ULONG)sizeof(response));
}

static VOID HdxScsiReadCapacity16(
    PHDX_ADAPTER_EXTENSION Ext,
    PSCSI_REQUEST_BLOCK Srb,
    const HDX_DEVICE_SNAPSHOT *Device)
{
    UCHAR *cdb = Srb->Cdb;
    UCHAR response[HDX_READ_CAPACITY16_LENGTH];
    ULONGLONG last_lba = 0;
    ULONG allocation;

    if (!HdxRequireCdb(Ext, Srb, 16)) {
        return;
    }
    if ((cdb[1] & 0x1Fu) != 0x10u) {
        HdxFailSrb(Ext, Srb, SCSI_SENSE_ILLEGAL_REQUEST, SCSI_ADSENSE_INVALID_CDB, 0x00);
        return;
    }
    allocation = HdxReadBe32(cdb + 10);
    if (Device->CapacityBlocks > 0) {
        last_lba = Device->CapacityBlocks - 1u;
    }
    HdxZero(response, (ULONG)sizeof(response));
    HdxWriteBe64(response, last_lba);
    HdxWriteBe32(response + 8, Device->BlockSize);
    /* LBPME (bit 7) and LBPRZ (bit 6): sparse thin store, trimmed blocks read
     * back as zero. Windows uses these together with VPD page 0xB2 to decide
     * whether the LUN supports SCSI UNMAP / volume retrim. */
    response[14] = 0xC0u;
    HdxCompleteDataIn(Ext, Srb, response, (ULONG)sizeof(response), allocation);
}

static VOID HdxScsiModeSense(
    PHDX_ADAPTER_EXTENSION Ext,
    PSCSI_REQUEST_BLOCK Srb,
    const HDX_DEVICE_SNAPSHOT *Device,
    BOOLEAN TenByte)
{
    UCHAR *cdb = Srb->Cdb;
    UCHAR response[8 + HDX_MODE_SENSE_PAGE_LENGTH];
    UCHAR page;
    UCHAR device_specific;
    ULONG allocation;
    ULONG length;

    if (!HdxRequireCdb(Ext, Srb, TenByte ? 10 : 6)) {
        return;
    }
    page = (UCHAR)(cdb[2] & 0x3Fu);
    if (page != MODE_PAGE_CACHING && page != MODE_SENSE_RETURN_ALL) {
        HdxFailSrb(Ext, Srb, SCSI_SENSE_ILLEGAL_REQUEST, SCSI_ADSENSE_INVALID_CDB, 0x00);
        return;
    }
    allocation = TenByte ? (ULONG)HdxReadBe16(cdb + 7) : (ULONG)cdb[4];
    device_specific = (UCHAR)(0x10u | (Device->ReadOnly ? 0x80u : 0u));

    HdxZero(response, (ULONG)sizeof(response));
    if (TenByte) {
        length = 8u + HDX_MODE_SENSE_PAGE_LENGTH;
        HdxWriteBe16(response, (USHORT)(length - 2u));
        response[3] = device_specific;
        response[8] = (UCHAR)MODE_PAGE_CACHING;
        response[9] = (UCHAR)HDX_MODE_SENSE_PAGE_LENGTH;
        /* WCE (byte 10, bit 2) stays clear: write cache is disabled. */
    } else {
        length = 4u + HDX_MODE_SENSE_PAGE_LENGTH;
        response[0] = (UCHAR)(length - 1u);
        response[2] = device_specific;
        response[4] = (UCHAR)MODE_PAGE_CACHING;
        response[5] = (UCHAR)HDX_MODE_SENSE_PAGE_LENGTH;
    }
    HdxCompleteDataIn(Ext, Srb, response, length, allocation);
}

static VOID HdxScsiStartStopUnit(PHDX_ADAPTER_EXTENSION Ext, PSCSI_REQUEST_BLOCK Srb)
{
    if (!HdxRequireCdb(Ext, Srb, 6)) {
        return;
    }
    Srb->DataTransferLength = 0;
    HdxCompleteGood(Ext, Srb);
}

static VOID HdxScsiReportLuns(PHDX_ADAPTER_EXTENSION Ext, PSCSI_REQUEST_BLOCK Srb)
{
    UCHAR *cdb = Srb->Cdb;
    UCHAR response[HDX_REPORT_LUNS_LENGTH];
    ULONG allocation;

    if (!HdxRequireCdb(Ext, Srb, 12)) {
        return;
    }
    if (cdb[2] != 0) {
        HdxFailSrb(Ext, Srb, SCSI_SENSE_ILLEGAL_REQUEST, SCSI_ADSENSE_INVALID_CDB, 0x00);
        return;
    }
    allocation = HdxReadBe32(cdb + 6);
    HdxZero(response, (ULONG)sizeof(response));
    HdxWriteBe32(response, 8);
    HdxCompleteDataIn(Ext, Srb, response, (ULONG)sizeof(response), allocation);
}

static VOID HdxScsiVerify(
    PHDX_ADAPTER_EXTENSION Ext,
    PSCSI_REQUEST_BLOCK Srb,
    const HDX_DEVICE_SNAPSHOT *Device)
{
    UCHAR *cdb = Srb->Cdb;
    UCHAR minimum_length;
    ULONGLONG lba = 0;
    ULONGLONG blocks = 0;

    switch (cdb[0]) {
    case SCSIOP_VERIFY6:
        minimum_length = 6;
        break;
    case SCSIOP_VERIFY:
        minimum_length = 10;
        break;
    case SCSIOP_VERIFY12:
        minimum_length = 12;
        break;
    default: /* SCSIOP_VERIFY16 */
        minimum_length = 16;
        break;
    }
    if (!HdxRequireCdb(Ext, Srb, minimum_length)) {
        return;
    }
    if ((cdb[1] & 0x02u) != 0) {
        /* Byte comparison requires data-out verification, which is not offered. */
        HdxFailSrb(Ext, Srb, SCSI_SENSE_ILLEGAL_REQUEST, SCSI_ADSENSE_INVALID_CDB, 0x00);
        return;
    }
    switch (cdb[0]) {
    case SCSIOP_VERIFY6:
        lba = (ULONGLONG)(
            (((ULONG)(cdb[1] & 0x1Fu)) << 16) | ((ULONG)cdb[2] << 8) | (ULONG)cdb[3]);
        blocks = (ULONGLONG)cdb[4];
        break;
    case SCSIOP_VERIFY:
        lba = (ULONGLONG)HdxReadBe32(cdb + 2);
        blocks = (ULONGLONG)HdxReadBe16(cdb + 7);
        break;
    case SCSIOP_VERIFY12:
        lba = (ULONGLONG)HdxReadBe32(cdb + 2);
        blocks = (ULONGLONG)HdxReadBe32(cdb + 6);
        break;
    default: /* SCSIOP_VERIFY16 */
        lba = HdxReadBe64(cdb + 2);
        blocks = (ULONGLONG)HdxReadBe32(cdb + 10);
        break;
    }
    if (!Device->Configured) {
        HdxFailSrb(Ext, Srb, SCSI_SENSE_NOT_READY, SCSI_ADSENSE_NO_MEDIA_IN_DEVICE, 0x00);
        return;
    }
    if (blocks != 0 && !HdxRangeValid(Device, lba, blocks)) {
        HdxFailSrb(Ext, Srb, SCSI_SENSE_ILLEGAL_REQUEST, SCSI_ADSENSE_ILLEGAL_BLOCK, 0x00);
        return;
    }
    Srb->DataTransferLength = 0;
    HdxCompleteGood(Ext, Srb);
}

static VOID HdxScsiUnmap(
    PHDX_ADAPTER_EXTENSION Ext,
    PSCSI_REQUEST_BLOCK Srb,
    const HDX_DEVICE_SNAPSHOT *Device)
{
    UCHAR *cdb = Srb->Cdb;
    ULONG parameter_length;
    PVOID address = NULL;
    const UCHAR *parameter_list;
    ULONG unmap_length;
    ULONG descriptor_length;
    ULONGLONG lba;
    ULONG block_count;
    UCHAR status;

    if (!HdxRequireCdb(Ext, Srb, 10)) {
        return;
    }
    if (!Device->Configured) {
        HdxFailSrb(Ext, Srb, SCSI_SENSE_NOT_READY, SCSI_ADSENSE_NO_MEDIA_IN_DEVICE, 0x00);
        return;
    }
    if (Device->ReadOnly) {
        HdxFailSrb(Ext, Srb, SCSI_SENSE_DATA_PROTECT, SCSI_ADSENSE_WRITE_PROTECT, 0x00);
        return;
    }
    if ((cdb[1] & 0x01u) != 0) {
        /* ANCHOR is not supported. */
        HdxFailSrb(Ext, Srb, SCSI_SENSE_ILLEGAL_REQUEST, SCSI_ADSENSE_INVALID_CDB, 0x00);
        return;
    }
    parameter_length = (ULONG)HdxReadBe16(cdb + 7);
    if (parameter_length < 8u ||
        parameter_length > Srb->DataTransferLength ||
        Srb->DataBuffer == NULL) {
        HdxFailSrb(Ext, Srb, SCSI_SENSE_ILLEGAL_REQUEST, SCSI_ADSENSE_INVALID_CDB, 0x00);
        return;
    }
    if (StorPortGetSystemAddress(Ext, Srb, &address) != STOR_STATUS_SUCCESS ||
        address == NULL) {
        HdxFailSrb(
            Ext,
            Srb,
            SCSI_SENSE_HARDWARE_ERROR,
            SCSI_ADSENSE_INTERNAL_TARGET_FAILURE,
            0x00);
        return;
    }
    parameter_list = (const UCHAR *)address;
    unmap_length = (ULONG)HdxReadBe16(parameter_list);
    descriptor_length = (ULONG)HdxReadBe16(parameter_list + 2);
    if ((descriptor_length % HDX_UNMAP_DESCRIPTOR_SIZE) != 0u ||
        descriptor_length < HDX_UNMAP_DESCRIPTOR_SIZE ||
        unmap_length != 6u + descriptor_length ||
        8u + descriptor_length > parameter_length) {
        HdxFailSrb(
            Ext,
            Srb,
            SCSI_SENSE_ILLEGAL_REQUEST,
            SCSI_ADSENSE_INVALID_FIELD_PARAMETER_LIST,
            0x00);
        return;
    }
    if (descriptor_length > HDX_UNMAP_DESCRIPTOR_SIZE) {
        /* Only one block descriptor per UNMAP command is accepted. */
        HdxFailSrb(
            Ext,
            Srb,
            SCSI_SENSE_ILLEGAL_REQUEST,
            SCSI_ADSENSE_INVALID_FIELD_PARAMETER_LIST,
            0x00);
        return;
    }
    lba = HdxReadBe64(parameter_list + 8);
    block_count = HdxReadBe32(parameter_list + 16);
    if (block_count == 0 ||
        block_count > HDX_MAX_REQUEST_BLOCKS ||
        !HdxRangeValid(Device, lba, (ULONGLONG)block_count)) {
        HdxFailSrb(Ext, Srb, SCSI_SENSE_ILLEGAL_REQUEST, SCSI_ADSENSE_ILLEGAL_BLOCK, 0x00);
        return;
    }
    status = HdxQueuePending(
        Ext,
        Srb,
        (UCHAR)HDX_OP_UNMAP,
        0u,
        lba,
        block_count,
        0u);
    if (status != SRB_STATUS_PENDING) {
        HdxCompleteStatus(Ext, Srb, status);
    }
}

static VOID HdxScsiSynchronizeCache(
    PHDX_ADAPTER_EXTENSION Ext,
    PSCSI_REQUEST_BLOCK Srb,
    const HDX_DEVICE_SNAPSHOT *Device,
    UCHAR MinimumCdbLength)
{
    UCHAR status;

    if (!HdxRequireCdb(Ext, Srb, MinimumCdbLength)) {
        return;
    }
    if (!Device->Configured) {
        HdxFailSrb(Ext, Srb, SCSI_SENSE_NOT_READY, SCSI_ADSENSE_NO_MEDIA_IN_DEVICE, 0x00);
        return;
    }
    status = HdxQueuePending(
        Ext,
        Srb,
        (UCHAR)HDX_OP_FLUSH,
        0u,
        0,
        0u,
        0u);
    if (status != SRB_STATUS_PENDING) {
        HdxCompleteStatus(Ext, Srb, status);
    }
}

static VOID HdxScsiReadWrite(
    PHDX_ADAPTER_EXTENSION Ext,
    PSCSI_REQUEST_BLOCK Srb,
    const HDX_DEVICE_SNAPSHOT *Device,
    BOOLEAN IsWrite,
    ULONGLONG Lba,
    ULONG BlockCount,
    BOOLEAN Fua)
{
    ULONG expected_length;
    UCHAR status;

    if (!Device->Configured) {
        HdxFailSrb(Ext, Srb, SCSI_SENSE_NOT_READY, SCSI_ADSENSE_NO_MEDIA_IN_DEVICE, 0x00);
        return;
    }
    if (BlockCount == 0 || BlockCount > HDX_MAX_REQUEST_BLOCKS) {
        HdxFailSrb(Ext, Srb, SCSI_SENSE_ILLEGAL_REQUEST, SCSI_ADSENSE_INVALID_CDB, 0x00);
        return;
    }
    expected_length = BlockCount * HDX_SUPPORTED_BLOCK_SIZE;
    if (Srb->DataTransferLength != expected_length || Srb->DataBuffer == NULL) {
        HdxFailSrb(Ext, Srb, SCSI_SENSE_ILLEGAL_REQUEST, SCSI_ADSENSE_INVALID_CDB, 0x00);
        return;
    }
    if (IsWrite && Device->ReadOnly) {
        HdxFailSrb(Ext, Srb, SCSI_SENSE_DATA_PROTECT, SCSI_ADSENSE_WRITE_PROTECT, 0x00);
        return;
    }
    if (!HdxRangeValid(Device, Lba, (ULONGLONG)BlockCount)) {
        HdxFailSrb(Ext, Srb, SCSI_SENSE_ILLEGAL_REQUEST, SCSI_ADSENSE_ILLEGAL_BLOCK, 0x00);
        return;
    }
    /*
     * Write data stays in the SRB buffer; GET_PENDING_REQUEST maps it with
     * StorPortGetSystemAddress when the request is delivered to user mode.
     */
    status = HdxQueuePending(
        Ext,
        Srb,
        IsWrite ? (UCHAR)HDX_OP_WRITE : (UCHAR)HDX_OP_READ,
        (IsWrite && Fua) ? HDX_REQ_FLAG_FUA : 0u,
        Lba,
        BlockCount,
        expected_length);
    if (status != SRB_STATUS_PENDING) {
        HdxCompleteStatus(Ext, Srb, status);
    }
}

static VOID HdxScsiReadWrite6(
    PHDX_ADAPTER_EXTENSION Ext,
    PSCSI_REQUEST_BLOCK Srb,
    const HDX_DEVICE_SNAPSHOT *Device,
    BOOLEAN IsWrite)
{
    UCHAR *cdb = Srb->Cdb;
    ULONGLONG lba;
    ULONG block_count;

    if (!HdxRequireCdb(Ext, Srb, 6)) {
        return;
    }
    lba = (ULONGLONG)(
        (((ULONG)(cdb[1] & 0x1Fu)) << 16) | ((ULONG)cdb[2] << 8) | (ULONG)cdb[3]);
    block_count = cdb[4] == 0 ? 256u : (ULONG)cdb[4];
    HdxScsiReadWrite(Ext, Srb, Device, IsWrite, lba, block_count, FALSE);
}

static VOID HdxScsiReadWrite10(
    PHDX_ADAPTER_EXTENSION Ext,
    PSCSI_REQUEST_BLOCK Srb,
    const HDX_DEVICE_SNAPSHOT *Device,
    BOOLEAN IsWrite)
{
    UCHAR *cdb = Srb->Cdb;
    ULONGLONG lba;
    ULONG block_count;

    if (!HdxRequireCdb(Ext, Srb, 10)) {
        return;
    }
    lba = (ULONGLONG)HdxReadBe32(cdb + 2);
    block_count = (ULONG)HdxReadBe16(cdb + 7);
    HdxScsiReadWrite(
        Ext,
        Srb,
        Device,
        IsWrite,
        lba,
        block_count,
        (cdb[1] & 0x08u) != 0);
}

static VOID HdxScsiReadWrite12(
    PHDX_ADAPTER_EXTENSION Ext,
    PSCSI_REQUEST_BLOCK Srb,
    const HDX_DEVICE_SNAPSHOT *Device,
    BOOLEAN IsWrite)
{
    UCHAR *cdb = Srb->Cdb;
    ULONGLONG lba;
    ULONG block_count;

    if (!HdxRequireCdb(Ext, Srb, 12)) {
        return;
    }
    lba = (ULONGLONG)HdxReadBe32(cdb + 2);
    block_count = HdxReadBe32(cdb + 6);
    HdxScsiReadWrite(
        Ext,
        Srb,
        Device,
        IsWrite,
        lba,
        block_count,
        (cdb[1] & 0x08u) != 0);
}

static VOID HdxScsiReadWrite16(
    PHDX_ADAPTER_EXTENSION Ext,
    PSCSI_REQUEST_BLOCK Srb,
    const HDX_DEVICE_SNAPSHOT *Device,
    BOOLEAN IsWrite)
{
    UCHAR *cdb = Srb->Cdb;
    ULONGLONG lba;
    ULONG block_count;

    if (!HdxRequireCdb(Ext, Srb, 16)) {
        return;
    }
    lba = HdxReadBe64(cdb + 2);
    block_count = HdxReadBe32(cdb + 10);
    HdxScsiReadWrite(
        Ext,
        Srb,
        Device,
        IsWrite,
        lba,
        block_count,
        (cdb[1] & 0x08u) != 0);
}

/* ------------------------------------------------------------------------- */
/* HwStartIo dispatch                                                        */
/* ------------------------------------------------------------------------- */

static VOID HdxExecuteScsi(PHDX_ADAPTER_EXTENSION Ext, PSCSI_REQUEST_BLOCK Srb)
{
    HDX_DEVICE_SNAPSHOT device;
    UCHAR *cdb = Srb->Cdb;

    if (Srb->PathId != 0) {
        HdxCompleteStatus(Ext, Srb, SRB_STATUS_INVALID_PATH_ID);
        return;
    }
    if (Srb->TargetId != 0) {
        HdxCompleteStatus(Ext, Srb, SRB_STATUS_INVALID_TARGET_ID);
        return;
    }
    if (Srb->Lun != 0) {
        HdxCompleteStatus(Ext, Srb, SRB_STATUS_INVALID_LUN);
        return;
    }
    HdxSnapshotDevice(Ext, &device);

    switch (cdb[0]) {
    case SCSIOP_TEST_UNIT_READY:
        HdxScsiTestUnitReady(Ext, Srb, &device);
        break;
    case SCSIOP_REQUEST_SENSE:
        HdxScsiRequestSense(Ext, Srb);
        break;
    case SCSIOP_INQUIRY:
        HdxScsiInquiry(Ext, Srb, &device);
        break;
    case SCSIOP_READ_CAPACITY:
        HdxScsiReadCapacity10(Ext, Srb, &device);
        break;
    case SCSIOP_READ_CAPACITY16:
        HdxScsiReadCapacity16(Ext, Srb, &device);
        break;
    case SCSIOP_MODE_SENSE:
        HdxScsiModeSense(Ext, Srb, &device, FALSE);
        break;
    case SCSIOP_MODE_SENSE10:
        HdxScsiModeSense(Ext, Srb, &device, TRUE);
        break;
    case SCSIOP_START_STOP_UNIT:
        HdxScsiStartStopUnit(Ext, Srb);
        break;
    case SCSIOP_REPORT_LUNS:
        HdxScsiReportLuns(Ext, Srb);
        break;
    case SCSIOP_READ6:
        HdxScsiReadWrite6(Ext, Srb, &device, FALSE);
        break;
    case SCSIOP_WRITE6:
        HdxScsiReadWrite6(Ext, Srb, &device, TRUE);
        break;
    case SCSIOP_READ:
        HdxScsiReadWrite10(Ext, Srb, &device, FALSE);
        break;
    case SCSIOP_WRITE:
        HdxScsiReadWrite10(Ext, Srb, &device, TRUE);
        break;
    case SCSIOP_READ12:
        HdxScsiReadWrite12(Ext, Srb, &device, FALSE);
        break;
    case SCSIOP_WRITE12:
        HdxScsiReadWrite12(Ext, Srb, &device, TRUE);
        break;
    case SCSIOP_READ16:
        HdxScsiReadWrite16(Ext, Srb, &device, FALSE);
        break;
    case SCSIOP_WRITE16:
        HdxScsiReadWrite16(Ext, Srb, &device, TRUE);
        break;
    case SCSIOP_VERIFY6:
    case SCSIOP_VERIFY:
    case SCSIOP_VERIFY12:
    case SCSIOP_VERIFY16:
        HdxScsiVerify(Ext, Srb, &device);
        break;
    case SCSIOP_UNMAP:
        HdxScsiUnmap(Ext, Srb, &device);
        break;
    case SCSIOP_SYNCHRONIZE_CACHE:
        HdxScsiSynchronizeCache(Ext, Srb, &device, 10);
        break;
    case SCSIOP_SYNCHRONIZE_CACHE16:
        HdxScsiSynchronizeCache(Ext, Srb, &device, 16);
        break;
    default:
        HdxFailSrb(Ext, Srb, SCSI_SENSE_ILLEGAL_REQUEST, SCSI_ADSENSE_ILLEGAL_COMMAND, 0x00);
        break;
    }
}

static UCHAR HdxAbortCommand(PHDX_ADAPTER_EXTENSION Ext, PSCSI_REQUEST_BLOCK Srb)
{
    Srb->DataTransferLength = 0;
    if (HdxAbortPending(Ext, (PSCSI_REQUEST_BLOCK)Srb->OriginalRequest)) {
        return SRB_STATUS_SUCCESS;
    }
    return SRB_STATUS_ABORT_FAILED;
}

static UCHAR HdxResetCommand(PHDX_ADAPTER_EXTENSION Ext, PSCSI_REQUEST_BLOCK Srb)
{
    Srb->DataTransferLength = 0;
    HdxCancelPending(Ext, SRB_STATUS_BUS_RESET);
    return SRB_STATUS_SUCCESS;
}

BOOLEAN HdxHwStartIo(PVOID DeviceExtension, PSCSI_REQUEST_BLOCK Srb)
{
    PHDX_ADAPTER_EXTENSION Ext = (PHDX_ADAPTER_EXTENSION)DeviceExtension;
    UCHAR status = SRB_STATUS_SUCCESS;

    if (Srb == NULL) {
        return FALSE;
    }
    if (Ext == NULL || Ext->Signature != HDX_VMD_SIGNATURE) {
        Srb->SrbStatus = SRB_STATUS_NO_DEVICE;
        if (Ext != NULL) {
            StorPortNotification(RequestComplete, Ext, Srb);
        }
        return TRUE;
    }

    switch (Srb->Function) {
    case SRB_FUNCTION_EXECUTE_SCSI:
        HdxExecuteScsi(Ext, Srb);
        return TRUE;

    case SRB_FUNCTION_ABORT_COMMAND:
        status = HdxAbortCommand(Ext, Srb);
        break;

    case SRB_FUNCTION_RESET_BUS:
    case SRB_FUNCTION_RESET_DEVICE:
    case SRB_FUNCTION_RESET_LOGICAL_UNIT:
        status = HdxResetCommand(Ext, Srb);
        break;

    case SRB_FUNCTION_FLUSH:
    case SRB_FUNCTION_SHUTDOWN:
    case SRB_FUNCTION_PNP:
    case SRB_FUNCTION_POWER:
        Srb->DataTransferLength = 0;
        status = SRB_STATUS_SUCCESS;
        break;

    case SRB_FUNCTION_IO_CONTROL:
    default:
        status = SRB_STATUS_BAD_FUNCTION;
        break;
    }

    if (status != SRB_STATUS_SUCCESS) {
        Srb->DataTransferLength = 0;
    }
    Srb->SrbStatus = status;
    StorPortNotification(RequestComplete, Ext, Srb);
    return TRUE;
}
