/*
 * HyperDrive X Storport virtual miniport - internal driver definitions.
 *
 * HyperDriveVmd is a single-LUN virtual disk. It owns no control device:
 * Storport handles IRP_MJ_DEVICE_CONTROL and routes
 * IOCTL_MINIPORT_PROCESS_SERVICE_IRP to HdxHwProcessServiceRequest, which
 * exchanges HDX_IOCTL_ENVELOPE requests with the user-mode service.
 *
 * SCSI commands that touch the virtual medium (READ, WRITE, SYNCHRONIZE CACHE,
 * UNMAP) are queued in a bounded FIFO (HDX_DRIVER_QUEUE_DEPTH entries) as
 * pending SRBs and converted to HDX_REQUEST_HEADER packets one at a time when
 * the service calls HDX_CMD_GET_PENDING_REQUEST. All other commands complete
 * synchronously in HwStartIo.
 *
 * Queue slot states:
 *   EMPTY      - unused
 *   QUEUED     - waiting for GET_PENDING; cancel/abort/reset may remove it
 *   DELIVERING - GET_PENDING is building/copying the packet (one at a time,
 *                guarded by DeliveryBusy); cancel/abort/reset only sets
 *                CancelPending/CancelStatus, and GET_PENDING completes the SRB
 *                with that status instead of delivering the packet
 *   DELIVERED  - packet handed to user mode; COMPLETE_REQUEST matches it by
 *                request_id; cancel/abort/reset may claim it and complete the
 *                SRB (a later stale completion is acknowledged and ignored)
 */
#ifndef HYPERDRIVE_VMD_H
#define HYPERDRIVE_VMD_H

#include <ntddk.h>
#include <ntddscsi.h>
#include <storport.h>

#include "../interfaces/hyperdrive_ioctl.h"

#define HDX_VMD_SIGNATURE 0x444D5648u /* 'HVMD' */
#define HDX_POOL_TAG 'xdhH'
#define HDX_VMD_BLOCK_SIZE HDX_SUPPORTED_BLOCK_SIZE

#define HDX_SLOT_EMPTY 0u
#define HDX_SLOT_QUEUED 1u
#define HDX_SLOT_DELIVERING 2u
#define HDX_SLOT_DELIVERED 3u

typedef struct _HDX_QUEUE_SLOT {
    ULONG State;
    ULONG CancelPending;
    UCHAR CancelStatus;
    UCHAR Opcode;
    UCHAR Reserved0;
    UCHAR Reserved1;
    ULONG RequestId;
    ULONG Flags;
    ULONG BlockCount;
    ULONG PayloadLength;      /* WRITE data bytes following the header */
    ULONG ExpectedReadLength; /* READ completion payload length */
    ULONGLONG Lba;
    ULONGLONG QueueOrder; /* FIFO ordering (smallest delivered first) */
    PSCSI_REQUEST_BLOCK Srb;
} HDX_QUEUE_SLOT, *PHDX_QUEUE_SLOT;

typedef struct _HDX_ADAPTER_EXTENSION {
    ULONG Signature;
    KSPIN_LOCK Lock;
    volatile LONG Stopping;
    BOOLEAN Configured;
    BOOLEAN ReadOnly;
    UCHAR SerialLength;
    UCHAR Reserved0;
    ULONGLONG CapacityBlocks;
    ULONG BlockSize;
    ULONG QueueDepth;
    ULONG NextRequestId;
    ULONG DeliveryBusy;
    ULONGLONG NextQueueOrder;
    UCHAR Vendor[16];
    UCHAR Product[32];
    UCHAR Serial[32];
    HDX_QUEUE_SLOT Queue[HDX_DRIVER_QUEUE_DEPTH];
    PVOID RequestBuffer; /* HDX_MAX_PACKET_SIZE, scratch while delivering */
    ULONGLONG CompletedRequests;
    ULONGLONG FailedRequests;
} HDX_ADAPTER_EXTENSION, *PHDX_ADAPTER_EXTENSION;

/* Entry points wired into HW_INITIALIZATION_DATA. */
ULONG HdxHwFindAdapter(
    PVOID DeviceExtension,
    PVOID HwContext,
    PVOID BusInformation,
    PVOID LowerDevice,
    PCHAR ArgumentString,
    PPORT_CONFIGURATION_INFORMATION ConfigInfo,
    PBOOLEAN Again);
BOOLEAN HdxHwInitialize(PVOID DeviceExtension);
BOOLEAN HdxHwStartIo(PVOID DeviceExtension, PSCSI_REQUEST_BLOCK Srb);
BOOLEAN HdxHwResetBus(PVOID DeviceExtension, ULONG PathId);
SCSI_ADAPTER_CONTROL_STATUS HdxHwAdapterControl(
    PVOID DeviceExtension,
    SCSI_ADAPTER_CONTROL_TYPE ControlType,
    PVOID Parameters);
VOID HdxHwFreeAdapterResources(PVOID DeviceExtension);
VOID HdxHwProcessServiceRequest(PVOID DeviceExtension, PVOID Irp);
VOID HdxHwCompleteServiceIrp(PVOID DeviceExtension);

/* scsi.c helpers shared with service.c and driver.c. */
VOID HdxCancelPending(PHDX_ADAPTER_EXTENSION Ext, UCHAR SrbStatus);
VOID HdxFailSrb(
    PHDX_ADAPTER_EXTENSION Ext,
    PSCSI_REQUEST_BLOCK Srb,
    UCHAR SenseKey,
    UCHAR Asc,
    UCHAR Ascq);
ULONG HdxCountActiveLocked(PHDX_ADAPTER_EXTENSION Ext);
VOID HdxRecordCompletion(PHDX_ADAPTER_EXTENSION Ext, BOOLEAN Failed);

/* service.c entry point called from HdxHwProcessServiceRequest. */
VOID HdxProcessServiceIrp(PHDX_ADAPTER_EXTENSION Ext, PVOID Irp);

#endif /* HYPERDRIVE_VMD_H */
