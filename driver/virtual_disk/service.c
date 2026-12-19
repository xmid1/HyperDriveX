/*
 * HyperDrive X Storport virtual miniport - service IRP processing.
 *
 * Storport forwards IOCTL_MINIPORT_PROCESS_SERVICE_IRP to
 * HdxHwProcessServiceRequest (driver.c) at PASSIVE_LEVEL. This file implements
 * the HDX_IOCTL_ENVELOPE protocol shared with the Windows service:
 *
 *   GET_VERSION          -> version descriptor (max_inflight = queue depth)
 *   GET_PENDING_REQUEST  -> oldest queued SCSI request packet (FIFO), or
 *                           Information=0 when the queue has no queued slot;
 *                           STATUS_DEVICE_BUSY if another delivery is active
 *   COMPLETE_REQUEST     -> completes the matching DELIVERED SRB; stale or
 *                           unknown request IDs are acknowledged and ignored
 *   QUERY_DEVICE_STATE   -> geometry, counters and active-slot count
 *   CONFIGURE_DEVICE     -> replaces geometry and identity
 *
 * Every request completes synchronously: Irp->IoStatus is filled and
 * StorPortCompleteServiceIrp is called before returning. All wire fields are
 * little-endian; helpers below encode and decode them byte by byte.
 */
#include "hyperdrive_vmd.h"

#define HDX_CONFIG_MAX_CAPACITY_BLOCKS (1ULL << 40)
#define HDX_MAX_SERIAL_LENGTH 32u

/* ------------------------------------------------------------------------- */
/* Little-endian wire helpers                                                */
/* ------------------------------------------------------------------------- */

static ULONG HdxSvcReadLe32(const UCHAR *Source)
{
    return (ULONG)Source[0] |
        ((ULONG)Source[1] << 8) |
        ((ULONG)Source[2] << 16) |
        ((ULONG)Source[3] << 24);
}

static ULONGLONG HdxSvcReadLe64(const UCHAR *Source)
{
    ULONGLONG low = (ULONGLONG)HdxSvcReadLe32(Source);
    ULONGLONG high = (ULONGLONG)HdxSvcReadLe32(Source + 4);

    return low | (high << 32);
}

static VOID HdxSvcWriteLe16(UCHAR *Destination, USHORT Value)
{
    Destination[0] = (UCHAR)(Value & 0xFFu);
    Destination[1] = (UCHAR)((Value >> 8) & 0xFFu);
}

static VOID HdxSvcWriteLe32(UCHAR *Destination, ULONG Value)
{
    Destination[0] = (UCHAR)(Value & 0xFFu);
    Destination[1] = (UCHAR)((Value >> 8) & 0xFFu);
    Destination[2] = (UCHAR)((Value >> 16) & 0xFFu);
    Destination[3] = (UCHAR)((Value >> 24) & 0xFFu);
}

static VOID HdxSvcWriteLe64(UCHAR *Destination, ULONGLONG Value)
{
    HdxSvcWriteLe32(Destination, (ULONG)(Value & 0xFFFFFFFFu));
    HdxSvcWriteLe32(Destination + 4, (ULONG)(Value >> 32));
}

static VOID HdxSvcCopy(PVOID Destination, const VOID *Source, ULONG Length)
{
    RtlCopyMemory(Destination, Source, (SIZE_T)Length);
}

static VOID HdxSvcZero(PVOID Destination, ULONG Length)
{
    RtlZeroMemory(Destination, (SIZE_T)Length);
}

/*
 * Writes a 16-byte response envelope followed by the response payload at
 * Buffer. Callers have already verified that OutputBufferLength is large
 * enough for HDX_IOCTL_ENVELOPE_SIZE + PayloadLength bytes.
 */
static VOID HdxSvcWriteResponseEnvelope(UCHAR *Buffer, ULONG Command, ULONG PayloadLength)
{
    HdxSvcWriteLe32(Buffer + 0, HDX_IOCTL_ENVELOPE_SIZE + PayloadLength);
    HdxSvcWriteLe32(Buffer + 4, HDX_ABI_VERSION);
    HdxSvcWriteLe32(Buffer + 8, Command);
    HdxSvcWriteLe32(Buffer + 12, PayloadLength);
}

/*
 * Completes the service IRP synchronously. Failed requests report zero bytes
 * transferred; successful requests report the number of response bytes
 * written to the system buffer.
 */
static VOID HdxSvcFinish(
    PHDX_ADAPTER_EXTENSION Ext,
    PIRP Irp,
    NTSTATUS Status,
    ULONG_PTR Information)
{
    Irp->IoStatus.Status = Status;
    Irp->IoStatus.Information = NT_SUCCESS(Status) ? Information : 0;
    (VOID)StorPortCompleteServiceIrp(Ext, Irp);
}

/*
 * Returns the number of leading serial bytes after trimming trailing NUL and
 * space padding. Zero means the serial field was empty or only padding.
 */
static UCHAR HdxSvcTrimSerialLength(const UCHAR *Serial)
{
    ULONG length = HDX_MAX_SERIAL_LENGTH;

    while (length > 0) {
        UCHAR value = Serial[length - 1];
        if (value != 0 && value != (UCHAR)' ') {
            break;
        }
        length--;
    }
    return (UCHAR)length;
}

/* ------------------------------------------------------------------------- */
/* HDX_CMD_GET_VERSION                                                       */
/* ------------------------------------------------------------------------- */

static VOID HdxSvcGetVersion(
    PHDX_ADAPTER_EXTENSION Ext,
    PIRP Irp,
    UCHAR *SystemBuffer,
    ULONG Command,
    const HDX_IOCTL_ENVELOPE *Envelope,
    ULONG OutputLength)
{
    KIRQL irql;
    ULONG queue_depth;
    UCHAR *payload;

    if (Envelope->payload_len != 0) {
        HdxSvcFinish(Ext, Irp, STATUS_INVALID_PARAMETER, 0);
        return;
    }
    if (OutputLength < HDX_IOCTL_ENVELOPE_SIZE + HDX_VERSION_INFO_SIZE) {
        HdxSvcFinish(Ext, Irp, STATUS_BUFFER_TOO_SMALL, 0);
        return;
    }

    KeAcquireSpinLock(&Ext->Lock, &irql);
    queue_depth = Ext->QueueDepth;
    KeReleaseSpinLock(&Ext->Lock, irql);
    if (queue_depth == 0) {
        queue_depth = HDX_DRIVER_QUEUE_DEPTH;
    }

    HdxSvcWriteResponseEnvelope(SystemBuffer, Command, HDX_VERSION_INFO_SIZE);
    payload = SystemBuffer + HDX_IOCTL_ENVELOPE_SIZE;
    HdxSvcZero(payload, HDX_VERSION_INFO_SIZE);
    HdxSvcWriteLe32(payload + 0, HDX_ABI_VERSION);
    HdxSvcWriteLe16(payload + 4, (USHORT)HDX_DRIVER_VERSION_MAJOR);
    HdxSvcWriteLe16(payload + 6, (USHORT)HDX_DRIVER_VERSION_MINOR);
    HdxSvcWriteLe16(payload + 8, (USHORT)HDX_DRIVER_VERSION_PATCH);
    HdxSvcWriteLe16(payload + 10, (USHORT)HDX_MAX_REQUEST_BLOCKS);
    HdxSvcWriteLe32(payload + 12, HDX_SUPPORTED_BLOCK_SIZE);
    HdxSvcWriteLe32(payload + 16, queue_depth);
    HdxSvcWriteLe32(payload + 20, HDX_CAPABILITIES);
    /* payload[24..40] reserved, already zeroed. */

    HdxSvcFinish(
        Ext,
        Irp,
        STATUS_SUCCESS,
        (ULONG_PTR)(HDX_IOCTL_ENVELOPE_SIZE + HDX_VERSION_INFO_SIZE));
}

/* ------------------------------------------------------------------------- */
/* HDX_CMD_QUERY_DEVICE_STATE                                                */
/* ------------------------------------------------------------------------- */

static VOID HdxSvcQueryState(
    PHDX_ADAPTER_EXTENSION Ext,
    PIRP Irp,
    UCHAR *SystemBuffer,
    ULONG Command,
    const HDX_IOCTL_ENVELOPE *Envelope,
    ULONG OutputLength)
{
    KIRQL irql;
    UCHAR flags;
    ULONGLONG capacity;
    ULONGLONG completed;
    ULONGLONG failed;
    ULONG block_size;
    ULONG queue_depth;
    ULONG in_flight;
    UCHAR *payload;

    if (Envelope->payload_len != 0) {
        HdxSvcFinish(Ext, Irp, STATUS_INVALID_PARAMETER, 0);
        return;
    }
    if (OutputLength < HDX_IOCTL_ENVELOPE_SIZE + HDX_DEVICE_STATE_SIZE) {
        HdxSvcFinish(Ext, Irp, STATUS_BUFFER_TOO_SMALL, 0);
        return;
    }

    KeAcquireSpinLock(&Ext->Lock, &irql);
    flags = Ext->ReadOnly ? (UCHAR)HDX_CONFIG_FLAG_READ_ONLY : 0u;
    capacity = Ext->CapacityBlocks;
    completed = Ext->CompletedRequests;
    failed = Ext->FailedRequests;
    block_size = Ext->BlockSize;
    queue_depth = Ext->QueueDepth;
    in_flight = HdxCountActiveLocked(Ext);
    KeReleaseSpinLock(&Ext->Lock, irql);

    if (block_size != HDX_SUPPORTED_BLOCK_SIZE) {
        block_size = HDX_SUPPORTED_BLOCK_SIZE;
    }
    if (queue_depth == 0) {
        queue_depth = HDX_DRIVER_QUEUE_DEPTH;
    }

    HdxSvcWriteResponseEnvelope(SystemBuffer, Command, HDX_DEVICE_STATE_SIZE);
    payload = SystemBuffer + HDX_IOCTL_ENVELOPE_SIZE;
    HdxSvcZero(payload, HDX_DEVICE_STATE_SIZE);
    HdxSvcWriteLe32(payload + 0, HDX_ABI_VERSION);
    HdxSvcWriteLe32(payload + 4, (ULONG)HDX_DEVICE_STATE_SIZE);
    HdxSvcWriteLe32(payload + 8, block_size);
    HdxSvcWriteLe32(payload + 12, (ULONG)flags);
    HdxSvcWriteLe64(payload + 16, capacity);
    HdxSvcWriteLe32(payload + 24, queue_depth);
    HdxSvcWriteLe32(payload + 28, in_flight);
    HdxSvcWriteLe64(payload + 32, completed);
    HdxSvcWriteLe64(payload + 40, failed);
    /* payload[48..64] reserved, already zeroed. */

    HdxSvcFinish(
        Ext,
        Irp,
        STATUS_SUCCESS,
        (ULONG_PTR)(HDX_IOCTL_ENVELOPE_SIZE + HDX_DEVICE_STATE_SIZE));
}

/* ------------------------------------------------------------------------- */
/* HDX_CMD_CONFIGURE_DEVICE                                                  */
/* ------------------------------------------------------------------------- */

static VOID HdxSvcConfigure(
    PHDX_ADAPTER_EXTENSION Ext,
    PIRP Irp,
    UCHAR *SystemBuffer,
    ULONG Command,
    const HDX_IOCTL_ENVELOPE *Envelope,
    ULONG OutputLength)
{
    const UCHAR *config;
    ULONG config_abi;
    ULONG header_size;
    ULONG block_size;
    ULONG flags;
    ULONGLONG capacity;
    ULONG reserved0;
    ULONG reserved1;
    UCHAR serial_length;
    KIRQL irql;

    if (Envelope->payload_len != HDX_DEVICE_CONFIG_SIZE) {
        HdxSvcFinish(Ext, Irp, STATUS_INVALID_PARAMETER, 0);
        return;
    }
    if (OutputLength < HDX_IOCTL_ENVELOPE_SIZE) {
        HdxSvcFinish(Ext, Irp, STATUS_BUFFER_TOO_SMALL, 0);
        return;
    }

    config = SystemBuffer + HDX_IOCTL_ENVELOPE_SIZE;
    config_abi = HdxSvcReadLe32(config + 0);
    header_size = HdxSvcReadLe32(config + 4);
    block_size = HdxSvcReadLe32(config + 8);
    flags = HdxSvcReadLe32(config + 12);
    capacity = HdxSvcReadLe64(config + 16);
    reserved0 = HdxSvcReadLe32(config + 104);
    reserved1 = HdxSvcReadLe32(config + 108);

    if (config_abi != HDX_ABI_VERSION ||
        header_size != HDX_DEVICE_CONFIG_SIZE ||
        block_size != HDX_SUPPORTED_BLOCK_SIZE ||
        (flags & ~HDX_CONFIG_FLAG_READ_ONLY) != 0 ||
        capacity == 0 ||
        capacity > HDX_CONFIG_MAX_CAPACITY_BLOCKS ||
        reserved0 != 0 ||
        reserved1 != 0) {
        HdxSvcFinish(Ext, Irp, STATUS_INVALID_PARAMETER, 0);
        return;
    }

    serial_length = HdxSvcTrimSerialLength(config + 72);
    if (serial_length == 0) {
        HdxSvcFinish(Ext, Irp, STATUS_INVALID_PARAMETER, 0);
        return;
    }

    KeAcquireSpinLock(&Ext->Lock, &irql);
    Ext->CapacityBlocks = capacity;
    Ext->BlockSize = block_size;
    Ext->ReadOnly = (flags & HDX_CONFIG_FLAG_READ_ONLY) != 0 ? TRUE : FALSE;
    HdxSvcCopy(Ext->Vendor, config + 24, (ULONG)sizeof(Ext->Vendor));
    HdxSvcCopy(Ext->Product, config + 40, (ULONG)sizeof(Ext->Product));
    HdxSvcCopy(Ext->Serial, config + 72, (ULONG)sizeof(Ext->Serial));
    Ext->SerialLength = serial_length;
    Ext->Configured = TRUE;
    KeReleaseSpinLock(&Ext->Lock, irql);

    /*
     * Let the port driver re-read INQUIRY, READ CAPACITY, MODE SENSE and the
     * readiness state. BusChangeDetected is issued outside the spin lock.
     */
    StorPortNotification(BusChangeDetected, Ext, (UCHAR)0);

    HdxSvcWriteResponseEnvelope(SystemBuffer, Command, 0);
    HdxSvcFinish(Ext, Irp, STATUS_SUCCESS, (ULONG_PTR)HDX_IOCTL_ENVELOPE_SIZE);
}

/* ------------------------------------------------------------------------- */
/* HDX_CMD_GET_PENDING_REQUEST                                               */
/* ------------------------------------------------------------------------- */

static VOID HdxSvcGetPending(
    PHDX_ADAPTER_EXTENSION Ext,
    PIRP Irp,
    UCHAR *SystemBuffer,
    ULONG Command,
    const HDX_IOCTL_ENVELOPE *Envelope,
    ULONG OutputLength)
{
    KIRQL irql;
    PHDX_QUEUE_SLOT slot;
    PHDX_QUEUE_SLOT candidate;
    ULONG index;
    ULONG opcode;
    ULONG flags;
    ULONG request_id;
    ULONG block_count;
    ULONG payload_length;
    ULONGLONG lba;
    PSCSI_REQUEST_BLOCK srb;
    UCHAR *buffer;
    PHDX_REQUEST_HEADER header;
    ULONG packet_length;
    PVOID address;
    BOOLEAN build_failed;
    BOOLEAN cancelled;
    BOOLEAN copy_failed;
    UCHAR cancel_status;

    if (Envelope->payload_len != 0) {
        HdxSvcFinish(Ext, Irp, STATUS_INVALID_PARAMETER, 0);
        return;
    }

    KeAcquireSpinLock(&Ext->Lock, &irql);
    if (Ext->DeliveryBusy != 0) {
        /* Only one GET_PENDING_REQUEST delivery may be in progress. */
        KeReleaseSpinLock(&Ext->Lock, irql);
        HdxSvcFinish(Ext, Irp, STATUS_DEVICE_BUSY, 0);
        return;
    }

    /* Pick the oldest QUEUED slot (FIFO by QueueOrder). */
    slot = NULL;
    for (index = 0; index < HDX_DRIVER_QUEUE_DEPTH; index++) {
        candidate = &Ext->Queue[index];
        if (candidate->State != HDX_SLOT_QUEUED) {
            continue;
        }
        if (slot == NULL || candidate->QueueOrder < slot->QueueOrder) {
            slot = candidate;
        }
    }
    if (slot == NULL) {
        KeReleaseSpinLock(&Ext->Lock, irql);
        /* Idle queue: STATUS_SUCCESS with zero bytes transferred. */
        HdxSvcFinish(Ext, Irp, STATUS_SUCCESS, 0);
        return;
    }
    if (Ext->RequestBuffer == NULL) {
        KeReleaseSpinLock(&Ext->Lock, irql);
        HdxSvcFinish(Ext, Irp, STATUS_UNSUCCESSFUL, 0);
        return;
    }

    payload_length = slot->PayloadLength;
    packet_length = HDX_PACKET_HEADER_SIZE + payload_length;
    if (payload_length > HDX_MAX_REQUEST_DATA_BYTES ||
        packet_length < HDX_PACKET_HEADER_SIZE ||
        packet_length > HDX_MAX_PACKET_SIZE) {
        /*
         * Defensive: slot payload lengths are bounded at queue time. Fail
         * the slot instead of stalling every later GET_PENDING.
         */
        srb = slot->Srb;
        HdxSvcZero(slot, (ULONG)sizeof(*slot));
        KeReleaseSpinLock(&Ext->Lock, irql);
        HdxRecordCompletion(Ext, TRUE);
        if (srb != NULL) {
            HdxFailSrb(
                Ext,
                srb,
                SCSI_SENSE_HARDWARE_ERROR,
                SCSI_ADSENSE_INTERNAL_TARGET_FAILURE,
                0x00);
        }
        HdxSvcFinish(Ext, Irp, STATUS_UNSUCCESSFUL, 0);
        return;
    }
    if (OutputLength < HDX_IOCTL_ENVELOPE_SIZE + packet_length) {
        /*
         * Leave the request queued so the caller can retry with a larger
         * output buffer without losing the SRB.
         */
        KeReleaseSpinLock(&Ext->Lock, irql);
        HdxSvcFinish(Ext, Irp, STATUS_BUFFER_TOO_SMALL, 0);
        return;
    }

    /*
     * Claim the slot for delivery. RequestBuffer is now owned by this call
     * until DeliveryBusy is cleared below.
     */
    slot->State = HDX_SLOT_DELIVERING;
    Ext->DeliveryBusy = 1;
    opcode = (ULONG)slot->Opcode;
    flags = slot->Flags;
    request_id = slot->RequestId;
    block_count = slot->BlockCount;
    lba = slot->Lba;
    srb = slot->Srb;
    KeReleaseSpinLock(&Ext->Lock, irql);

    /*
     * Build the packet outside the spin lock. For WRITE requests the data is
     * copied from the still-pending SRB at PASSIVE_LEVEL (the slot cannot be
     * completed by cancel/abort/reset while it is DELIVERING).
     */
    buffer = (UCHAR *)Ext->RequestBuffer;
    header = (PHDX_REQUEST_HEADER)buffer;
    packet_length = HDX_PACKET_HEADER_SIZE + payload_length;
    HdxSvcZero(buffer, HDX_PACKET_HEADER_SIZE);
    header->abi_version = HDX_ABI_VERSION;
    header->header_size = HDX_PACKET_HEADER_SIZE;
    header->total_size = packet_length;
    header->request_id = request_id;
    header->opcode = opcode;
    header->flags = flags;
    header->lba = lba;
    header->block_count = block_count;
    header->block_size = opcode == HDX_OP_FLUSH ? 0u : HDX_SUPPORTED_BLOCK_SIZE;
    header->payload_len = payload_length;
    header->reserved0 = 0;
    header->reserved1 = 0;
    header->reserved2 = 0;

    copy_failed = FALSE;
    if (opcode == HDX_OP_WRITE && payload_length > 0) {
        address = NULL;
        if (srb == NULL || srb->DataBuffer == NULL ||
            srb->DataTransferLength < payload_length ||
            StorPortGetSystemAddress(Ext, srb, &address) != STOR_STATUS_SUCCESS ||
            address == NULL) {
            copy_failed = TRUE;
        } else {
            HdxSvcCopy(buffer + HDX_PACKET_HEADER_SIZE, address, payload_length);
        }
    }

    /*
     * Copy the packet into the caller's system buffer while RequestBuffer is
     * still owned by this call. If the slot was cancelled meanwhile, the IRP
     * finishes with zero bytes transferred and these bytes are ignored.
     */
    if (!copy_failed) {
        HdxSvcWriteResponseEnvelope(SystemBuffer, Command, packet_length);
        HdxSvcCopy(
            SystemBuffer + HDX_IOCTL_ENVELOPE_SIZE,
            buffer,
            packet_length);
    }

    /*
     * Publish the delivery. Cancel/abort/reset may have flagged this slot
     * while it was DELIVERING; honour that flag here by completing the SRB
     * with the recorded status instead of delivering the packet.
     */
    KeAcquireSpinLock(&Ext->Lock, &irql);
    cancelled = FALSE;
    cancel_status = 0;
    build_failed = FALSE;
    if (slot->State != HDX_SLOT_DELIVERING) {
        /* Defensive: no other path clears a DELIVERING slot. */
        cancelled = TRUE;
        cancel_status = SRB_STATUS_ABORTED;
    } else if (slot->CancelPending) {
        cancelled = TRUE;
        cancel_status = slot->CancelStatus;
        HdxSvcZero(slot, (ULONG)sizeof(*slot));
    } else if (copy_failed) {
        build_failed = TRUE;
        HdxSvcZero(slot, (ULONG)sizeof(*slot));
    } else {
        slot->State = HDX_SLOT_DELIVERED;
    }
    Ext->DeliveryBusy = 0;
    KeReleaseSpinLock(&Ext->Lock, irql);

    if (cancelled || build_failed) {
        HdxRecordCompletion(Ext, TRUE);
        if (srb != NULL) {
            if (build_failed || cancel_status == 0) {
                HdxFailSrb(
                    Ext,
                    srb,
                    SCSI_SENSE_HARDWARE_ERROR,
                    SCSI_ADSENSE_INTERNAL_TARGET_FAILURE,
                    0x00);
            } else {
                srb->DataTransferLength = 0;
                srb->SrbStatus = cancel_status;
                StorPortNotification(RequestComplete, Ext, srb);
            }
        }
        /* Nothing was delivered: report an idle queue to user mode. */
        HdxSvcFinish(Ext, Irp, STATUS_SUCCESS, 0);
        return;
    }

    HdxSvcFinish(
        Ext,
        Irp,
        STATUS_SUCCESS,
        (ULONG_PTR)(HDX_IOCTL_ENVELOPE_SIZE + packet_length));
}

/* ------------------------------------------------------------------------- */
/* HDX_CMD_COMPLETE_REQUEST                                                  */
/* ------------------------------------------------------------------------- */

static VOID HdxSvcMapCompletionStatus(
    ULONG Status,
    UCHAR *SenseKey,
    UCHAR *Asc,
    UCHAR *Ascq)
{
    *Ascq = 0;

    switch (Status) {
    case HDX_STATUS_OUT_OF_RANGE:
        *SenseKey = SCSI_SENSE_ILLEGAL_REQUEST;
        *Asc = SCSI_ADSENSE_ILLEGAL_BLOCK; /* 0x21 */
        break;

    case HDX_STATUS_NOT_CONNECTED:
        *SenseKey = SCSI_SENSE_NOT_READY;
        *Asc = SCSI_ADSENSE_NO_MEDIA_IN_DEVICE; /* 0x3A */
        break;

    case HDX_STATUS_UNSUPPORTED:
        *SenseKey = SCSI_SENSE_ILLEGAL_REQUEST;
        *Asc = SCSI_ADSENSE_ILLEGAL_COMMAND; /* 0x20 */
        break;

    case HDX_STATUS_IO_ERROR:
        *SenseKey = SCSI_SENSE_MEDIUM_ERROR;
        *Asc = SCSI_ADSENSE_UNRECOVERED_ERROR; /* 0x11 */
        break;

    case HDX_STATUS_TIMEOUT:
        *SenseKey = SCSI_SENSE_ABORTED_COMMAND;
        *Asc = 0x08; /* logical unit communication time-out */
        break;

    case HDX_STATUS_BUSY:
    case HDX_STATUS_CANCELLED:
        *SenseKey = SCSI_SENSE_ABORTED_COMMAND;
        *Asc = 0x00;
        break;

    case HDX_STATUS_INVALID_REQUEST:
        *SenseKey = SCSI_SENSE_ILLEGAL_REQUEST;
        *Asc = SCSI_ADSENSE_INVALID_CDB; /* 0x24 */
        break;

    case HDX_STATUS_INTERNAL:
    case HDX_STATUS_BUFFER_TOO_SMALL:
    default:
        *SenseKey = SCSI_SENSE_HARDWARE_ERROR;
        *Asc = SCSI_ADSENSE_INTERNAL_TARGET_FAILURE; /* 0x44 */
        break;
    }
}

static VOID HdxSvcCompleteRequest(
    PHDX_ADAPTER_EXTENSION Ext,
    PIRP Irp,
    UCHAR *SystemBuffer,
    ULONG Command,
    const HDX_IOCTL_ENVELOPE *Envelope,
    ULONG OutputLength)
{
    const UCHAR *packet;
    ULONG packet_length;
    ULONG abi_version;
    ULONG header_size;
    ULONG total_size;
    ULONG request_id;
    ULONG completion_status;
    ULONG payload_length;
    ULONG reserved0;
    ULONGLONG reserved1;
    ULONGLONG reserved2;
    KIRQL irql;
    PSCSI_REQUEST_BLOCK srb = NULL;
    PHDX_QUEUE_SLOT slot;
    ULONG index;
    UCHAR opcode = 0;
    ULONG expected_read_length = 0;
    ULONG pending_block_count = 0;
    BOOLEAN claimed = FALSE;
    BOOLEAN semantic_ok = TRUE;

    packet_length = Envelope->payload_len;
    if (packet_length < HDX_PACKET_HEADER_SIZE ||
        packet_length > HDX_MAX_PACKET_SIZE) {
        HdxSvcFinish(Ext, Irp, STATUS_INVALID_PARAMETER, 0);
        return;
    }
    if (OutputLength < HDX_IOCTL_ENVELOPE_SIZE) {
        HdxSvcFinish(Ext, Irp, STATUS_BUFFER_TOO_SMALL, 0);
        return;
    }

    packet = SystemBuffer + HDX_IOCTL_ENVELOPE_SIZE;
    abi_version = HdxSvcReadLe32(packet + 0);
    header_size = HdxSvcReadLe32(packet + 4);
    total_size = HdxSvcReadLe32(packet + 8);
    request_id = HdxSvcReadLe32(packet + 12);
    completion_status = HdxSvcReadLe32(packet + 16);
    payload_length = HdxSvcReadLe32(packet + 24);
    reserved0 = HdxSvcReadLe32(packet + 28);
    reserved1 = HdxSvcReadLe64(packet + 48);
    reserved2 = HdxSvcReadLe64(packet + 56);

    if (abi_version != HDX_ABI_VERSION ||
        header_size != HDX_PACKET_HEADER_SIZE ||
        total_size != packet_length ||
        request_id == 0 ||
        completion_status > HDX_STATUS_BUFFER_TOO_SMALL ||
        payload_length != packet_length - HDX_PACKET_HEADER_SIZE ||
        payload_length > HDX_MAX_REQUEST_DATA_BYTES ||
        reserved0 != 0 ||
        reserved1 != 0 ||
        reserved2 != 0) {
        HdxSvcFinish(Ext, Irp, STATUS_INVALID_PARAMETER, 0);
        return;
    }

    /*
     * Claim the matching DELIVERED request only. Completions for a queued or
     * in-delivery request, an idle queue, or an older request (for example
     * after a reset or abort) are stale and are acknowledged without
     * touching any SRB or slot.
     */
    KeAcquireSpinLock(&Ext->Lock, &irql);
    for (index = 0; index < HDX_DRIVER_QUEUE_DEPTH; index++) {
        slot = &Ext->Queue[index];
        if (slot->State == HDX_SLOT_DELIVERED && slot->RequestId == request_id) {
            srb = slot->Srb;
            opcode = slot->Opcode;
            expected_read_length = slot->ExpectedReadLength;
            pending_block_count = slot->BlockCount;
            HdxSvcZero(slot, (ULONG)sizeof(*slot));
            claimed = TRUE;
            break;
        }
    }
    KeReleaseSpinLock(&Ext->Lock, irql);

    if (!claimed) {
        HdxSvcWriteResponseEnvelope(SystemBuffer, Command, 0);
        HdxSvcFinish(Ext, Irp, STATUS_SUCCESS, (ULONG_PTR)HDX_IOCTL_ENVELOPE_SIZE);
        return;
    }
    if (srb == NULL) {
        HdxSvcFinish(Ext, Irp, STATUS_INVALID_PARAMETER, 0);
        return;
    }

    /*
     * Validate the completion against the request that was claimed. A
     * syntactically valid completion with a mismatched payload is a service
     * bug; fail the SRB instead of leaving it pending forever.
     */
    if (completion_status == HDX_STATUS_SUCCESS) {
        switch (opcode) {
        case HDX_OP_READ:
            if (pending_block_count == 0 ||
                expected_read_length == 0 ||
                payload_length != expected_read_length) {
                semantic_ok = FALSE;
            }
            break;

        case HDX_OP_WRITE:
            if (pending_block_count == 0 || payload_length != 0) {
                semantic_ok = FALSE;
            }
            break;

        case HDX_OP_FLUSH:
        case HDX_OP_UNMAP:
            if (payload_length != 0) {
                semantic_ok = FALSE;
            }
            break;

        default:
            semantic_ok = FALSE;
            break;
        }
    } else if (payload_length != 0) {
        semantic_ok = FALSE;
    }

    if (!semantic_ok) {
        HdxRecordCompletion(Ext, TRUE);
        HdxFailSrb(Ext, srb, SCSI_SENSE_ABORTED_COMMAND, 0x00, 0x00);
        HdxSvcFinish(Ext, Irp, STATUS_INVALID_PARAMETER, 0);
        return;
    }

    if (completion_status == HDX_STATUS_SUCCESS) {
        switch (opcode) {
        case HDX_OP_READ:
        {
            PVOID address = NULL;

            if (srb->DataBuffer == NULL ||
                srb->DataTransferLength < payload_length ||
                StorPortGetSystemAddress(Ext, srb, &address) != STOR_STATUS_SUCCESS ||
                address == NULL) {
                HdxRecordCompletion(Ext, TRUE);
                HdxFailSrb(
                    Ext,
                    srb,
                    SCSI_SENSE_HARDWARE_ERROR,
                    SCSI_ADSENSE_INTERNAL_TARGET_FAILURE,
                    0x00);
            } else {
                HdxSvcCopy(
                    address,
                    packet + HDX_PACKET_HEADER_SIZE,
                    payload_length);
                srb->DataTransferLength = payload_length;
                srb->ScsiStatus = SCSISTAT_GOOD;
                srb->SrbStatus = SRB_STATUS_SUCCESS;
                HdxRecordCompletion(Ext, FALSE);
                StorPortNotification(RequestComplete, Ext, srb);
            }
            break;
        }

        case HDX_OP_WRITE:
            /* DataTransferLength already describes the completed transfer. */
            srb->ScsiStatus = SCSISTAT_GOOD;
            srb->SrbStatus = SRB_STATUS_SUCCESS;
            HdxRecordCompletion(Ext, FALSE);
            StorPortNotification(RequestComplete, Ext, srb);
            break;

        case HDX_OP_FLUSH:
        case HDX_OP_UNMAP:
            srb->DataTransferLength = 0;
            srb->ScsiStatus = SCSISTAT_GOOD;
            srb->SrbStatus = SRB_STATUS_SUCCESS;
            HdxRecordCompletion(Ext, FALSE);
            StorPortNotification(RequestComplete, Ext, srb);
            break;

        default:
            /* Unreachable: semantic_ok rejects unknown opcodes above. */
            HdxRecordCompletion(Ext, TRUE);
            HdxFailSrb(Ext, srb, SCSI_SENSE_ABORTED_COMMAND, 0x00, 0x00);
            break;
        }
    } else {
        UCHAR sense_key = SCSI_SENSE_HARDWARE_ERROR;
        UCHAR asc = SCSI_ADSENSE_INTERNAL_TARGET_FAILURE;
        UCHAR ascq = 0;

        HdxSvcMapCompletionStatus(completion_status, &sense_key, &asc, &ascq);
        HdxRecordCompletion(Ext, TRUE);
        HdxFailSrb(Ext, srb, sense_key, asc, ascq);
    }

    HdxSvcWriteResponseEnvelope(SystemBuffer, Command, 0);
    HdxSvcFinish(Ext, Irp, STATUS_SUCCESS, (ULONG_PTR)HDX_IOCTL_ENVELOPE_SIZE);
}

/* ------------------------------------------------------------------------- */
/* IOCTL entry point                                                         */
/* ------------------------------------------------------------------------- */

VOID HdxProcessServiceIrp(PHDX_ADAPTER_EXTENSION Ext, PVOID IrpPointer)
{
    PIRP irp = (PIRP)IrpPointer;
    PIO_STACK_LOCATION stack;
    ULONG input_length;
    ULONG output_length;
    UCHAR *system_buffer;
    HDX_IOCTL_ENVELOPE envelope;

    if (irp == NULL) {
        return;
    }
    if (Ext == NULL) {
        irp->IoStatus.Status = STATUS_INVALID_DEVICE_REQUEST;
        irp->IoStatus.Information = 0;
        return;
    }

    stack = IoGetCurrentIrpStackLocation(irp);
    input_length = stack->Parameters.DeviceIoControl.InputBufferLength;
    output_length = stack->Parameters.DeviceIoControl.OutputBufferLength;
    system_buffer = (UCHAR *)irp->AssociatedIrp.SystemBuffer;

    if (system_buffer == NULL || input_length < HDX_IOCTL_ENVELOPE_SIZE) {
        HdxSvcFinish(Ext, irp, STATUS_INVALID_PARAMETER, 0);
        return;
    }

    envelope.size = HdxSvcReadLe32(system_buffer + 0);
    envelope.abi_version = HdxSvcReadLe32(system_buffer + 4);
    envelope.command = HdxSvcReadLe32(system_buffer + 8);
    envelope.payload_len = HdxSvcReadLe32(system_buffer + 12);

    if (envelope.abi_version != HDX_ABI_VERSION ||
        envelope.size != input_length ||
        envelope.payload_len != input_length - HDX_IOCTL_ENVELOPE_SIZE ||
        envelope.command < HDX_CMD_GET_VERSION ||
        envelope.command > HDX_CMD_CONFIGURE_DEVICE) {
        HdxSvcFinish(Ext, irp, STATUS_INVALID_PARAMETER, 0);
        return;
    }

    switch (envelope.command) {
    case HDX_CMD_GET_VERSION:
        HdxSvcGetVersion(
            Ext,
            irp,
            system_buffer,
            envelope.command,
            &envelope,
            output_length);
        break;

    case HDX_CMD_GET_PENDING_REQUEST:
        HdxSvcGetPending(
            Ext,
            irp,
            system_buffer,
            envelope.command,
            &envelope,
            output_length);
        break;

    case HDX_CMD_COMPLETE_REQUEST:
        HdxSvcCompleteRequest(
            Ext,
            irp,
            system_buffer,
            envelope.command,
            &envelope,
            output_length);
        break;

    case HDX_CMD_QUERY_DEVICE_STATE:
        HdxSvcQueryState(
            Ext,
            irp,
            system_buffer,
            envelope.command,
            &envelope,
            output_length);
        break;

    case HDX_CMD_CONFIGURE_DEVICE:
        HdxSvcConfigure(
            Ext,
            irp,
            system_buffer,
            envelope.command,
            &envelope,
            output_length);
        break;

    default:
        /* Unreachable: the envelope command range was validated above. */
        HdxSvcFinish(Ext, irp, STATUS_INVALID_PARAMETER, 0);
        break;
    }
}
