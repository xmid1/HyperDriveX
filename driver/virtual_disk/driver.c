/*
 * HyperDrive X Storport virtual miniport - driver entry and adapter callbacks.
 *
 * The adapter exposes a single LUN (bus 0, target 0, LUN 0). It does not own
 * a control device: Storport forwards IOCTL_MINIPORT_PROCESS_SERVICE_IRP to
 * HdxHwProcessServiceRequest, which is implemented in service.c.
 */
#include "hyperdrive_vmd.h"

NTSTATUS DriverEntry(PDRIVER_OBJECT DriverObject, PUNICODE_STRING RegistryPath);

#ifdef ALLOC_PRAGMA
#pragma alloc_text(INIT, DriverEntry)
#endif

static VOID HdxSetPadded(
    UCHAR *Destination,
    ULONG DestinationLength,
    const char *Source,
    ULONG SourceLength)
{
    ULONG copy_length = SourceLength;

    if (copy_length > DestinationLength) {
        copy_length = DestinationLength;
    }
    RtlFillMemory(Destination, (SIZE_T)DestinationLength, ' ');
    if (copy_length > 0) {
        RtlCopyMemory(Destination, Source, (SIZE_T)copy_length);
    }
}

static VOID HdxInitDefaults(PHDX_ADAPTER_EXTENSION Ext)
{
    RtlZeroMemory(Ext, sizeof(*Ext));
    Ext->Signature = HDX_VMD_SIGNATURE;
    KeInitializeSpinLock(&Ext->Lock);
    Ext->Stopping = 0;
    Ext->Configured = FALSE;
    Ext->ReadOnly = FALSE;
    Ext->CapacityBlocks = 0;
    Ext->BlockSize = HDX_VMD_BLOCK_SIZE;
    Ext->QueueDepth = HDX_DRIVER_QUEUE_DEPTH;
    Ext->NextRequestId = 0;
    Ext->DeliveryBusy = 0;
    Ext->NextQueueOrder = 0;
    HdxSetPadded(Ext->Vendor, (ULONG)sizeof(Ext->Vendor), "HyperDrv", 8);
    HdxSetPadded(Ext->Product, (ULONG)sizeof(Ext->Product), "X Virtual Disk", 14);
    HdxSetPadded(Ext->Serial, (ULONG)sizeof(Ext->Serial), "HDX-VMD-00000001", 16);
    Ext->SerialLength = 16;
    /* Ext->Queue[] is all HDX_SLOT_EMPTY after the zeroing above. */
    Ext->RequestBuffer = NULL;
    Ext->CompletedRequests = 0;
    Ext->FailedRequests = 0;
}

/*
 * Registers the miniport callbacks with Storport.
 *
 * The HW_INITIALIZATION_DATA layout used here is the Windows 8+ definition
 * from <storport.h>. The block is zeroed and assigned field by field so no
 * optional callback (HwBuildIo, tracing, WMI, unit control) is left with an
 * indeterminate value.
 */
NTSTATUS DriverEntry(PDRIVER_OBJECT DriverObject, PUNICODE_STRING RegistryPath)
{
    HW_INITIALIZATION_DATA data;
    NTSTATUS status;

    RtlZeroMemory(&data, sizeof(data));
    data.HwInitializationDataSize = (ULONG)sizeof(HW_INITIALIZATION_DATA);
    data.AdapterInterfaceType = Internal;
    data.HwInitialize = HdxHwInitialize;
    data.HwStartIo = HdxHwStartIo;
    data.HwFindAdapter = (PVOID)HdxHwFindAdapter;
    data.HwResetBus = HdxHwResetBus;
    data.DeviceExtensionSize = (ULONG)sizeof(HDX_ADAPTER_EXTENSION);
    data.MapBuffers = STOR_MAP_ALL_BUFFERS_INCLUDING_READ_WRITE;
    data.NeedPhysicalAddresses = FALSE;
    data.TaggedQueuing = FALSE;
    data.AutoRequestSense = TRUE;
    data.MultipleRequestPerLu = TRUE;
    data.HwAdapterControl = HdxHwAdapterControl;
    data.HwFreeAdapterResources = HdxHwFreeAdapterResources;
    data.HwProcessServiceRequest = HdxHwProcessServiceRequest;
    data.HwCompleteServiceIrp = HdxHwCompleteServiceIrp;
    data.FeatureSupport =
        STOR_FEATURE_VIRTUAL_MINIPORT | STOR_FEATURE_ADAPTER_NOT_REQUIRE_IO_PORT;
    data.SrbTypeFlags = SRB_TYPE_FLAG_SCSI_REQUEST_BLOCK;
    data.AddressTypeFlags = ADDRESS_TYPE_FLAG_BTL8;

    status = (NTSTATUS)StorPortInitialize(DriverObject, RegistryPath, &data, NULL);
    return status;
}

ULONG HdxHwFindAdapter(
    PVOID DeviceExtension,
    PVOID HwContext,
    PVOID BusInformation,
    PVOID LowerDevice,
    PCHAR ArgumentString,
    PPORT_CONFIGURATION_INFORMATION ConfigInfo,
    PBOOLEAN Again)
{
    PHDX_ADAPTER_EXTENSION Ext = (PHDX_ADAPTER_EXTENSION)DeviceExtension;
    PVOID buffer = NULL;
    ULONG status;

    UNREFERENCED_PARAMETER(HwContext);
    UNREFERENCED_PARAMETER(BusInformation);
    UNREFERENCED_PARAMETER(LowerDevice);
    UNREFERENCED_PARAMETER(ArgumentString);

    if (Ext == NULL || ConfigInfo == NULL || Again == NULL) {
        return SP_RETURN_BAD_CONFIG;
    }

    HdxInitDefaults(Ext);

    /*
     * The request packet buffer is driver-owned scratch used while
     * GET_PENDING_REQUEST builds one packet at a time (outside the spin lock)
     * so write payloads never need a per-slot copy in the queue.
     */
    status = StorPortAllocatePool(Ext, HDX_MAX_PACKET_SIZE, HDX_POOL_TAG, &buffer);
    if (status != STOR_STATUS_SUCCESS || buffer == NULL) {
        return SP_RETURN_ERROR;
    }
    RtlZeroMemory(buffer, (SIZE_T)HDX_MAX_PACKET_SIZE);
    Ext->RequestBuffer = buffer;

    /* Storport preinitializes the structure; only override what we need. */
    ConfigInfo->VirtualDevice = TRUE;
    ConfigInfo->ScatterGather = TRUE;
    ConfigInfo->Master = TRUE;
    ConfigInfo->CachesData = FALSE;
    ConfigInfo->MaximumTransferLength = HDX_MAX_REQUEST_DATA_BYTES;
    ConfigInfo->NumberOfPhysicalBreaks = HDX_MAX_REQUEST_BLOCKS;
    ConfigInfo->NumberOfBuses = 1;
    ConfigInfo->MaximumNumberOfTargets = 1;
    ConfigInfo->MaximumNumberOfLogicalUnits = 1;
    ConfigInfo->AlignmentMask = FILE_LONG_ALIGNMENT;
    ConfigInfo->SynchronizationModel = StorSynchronizeFullDuplex;
    ConfigInfo->WmiDataProvider = FALSE;
    *Again = FALSE;
    return SP_RETURN_FOUND;
}

BOOLEAN HdxHwInitialize(PVOID DeviceExtension)
{
    PHDX_ADAPTER_EXTENSION Ext = (PHDX_ADAPTER_EXTENSION)DeviceExtension;

    if (Ext == NULL || Ext->Signature != HDX_VMD_SIGNATURE) {
        return FALSE;
    }
    (VOID)InterlockedExchange(&Ext->Stopping, 0);
    /*
     * Advertise the bounded multi-entry queue depth (HDX_DRIVER_QUEUE_DEPTH)
     * to Storport. The queue depth call is advisory here; failure must not
     * prevent the adapter from starting.
     */
    (VOID)StorPortSetDeviceQueueDepth(Ext, 0, 0, 0, Ext->QueueDepth);
    return TRUE;
}

BOOLEAN HdxHwResetBus(PVOID DeviceExtension, ULONG PathId)
{
    PHDX_ADAPTER_EXTENSION Ext = (PHDX_ADAPTER_EXTENSION)DeviceExtension;

    if (Ext == NULL || PathId != 0) {
        return FALSE;
    }
    HdxCancelPending(Ext, SRB_STATUS_BUS_RESET);
    return TRUE;
}

static VOID HdxMarkSupported(
    PSCSI_SUPPORTED_CONTROL_TYPE_LIST List,
    SCSI_ADAPTER_CONTROL_TYPE ControlType)
{
    if (List != NULL && (ULONG)ControlType < List->MaxControlType) {
        List->SupportedTypeList[(ULONG)ControlType] = TRUE;
    }
}

SCSI_ADAPTER_CONTROL_STATUS HdxHwAdapterControl(
    PVOID DeviceExtension,
    SCSI_ADAPTER_CONTROL_TYPE ControlType,
    PVOID Parameters)
{
    PHDX_ADAPTER_EXTENSION Ext = (PHDX_ADAPTER_EXTENSION)DeviceExtension;
    PSCSI_SUPPORTED_CONTROL_TYPE_LIST list;

    switch (ControlType) {
    case ScsiQuerySupportedControlTypes:
        list = (PSCSI_SUPPORTED_CONTROL_TYPE_LIST)Parameters;
        if (list == NULL) {
            return ScsiAdapterControlUnsuccessful;
        }
        HdxMarkSupported(list, ScsiQuerySupportedControlTypes);
        HdxMarkSupported(list, ScsiStopAdapter);
        HdxMarkSupported(list, ScsiRestartAdapter);
        return ScsiAdapterControlSuccess;

    case ScsiStopAdapter:
        if (Ext == NULL) {
            return ScsiAdapterControlUnsuccessful;
        }
        /*
         * May be called at DIRQL with the interrupt spin lock held. Only the
         * atomic flag is touched here; no spin lock is acquired and no
         * StorPortNotification is issued from this path.
         */
        (VOID)InterlockedExchange(&Ext->Stopping, 1);
        return ScsiAdapterControlSuccess;

    case ScsiRestartAdapter:
        if (Ext == NULL) {
            return ScsiAdapterControlUnsuccessful;
        }
        (VOID)InterlockedExchange(&Ext->Stopping, 0);
        return ScsiAdapterControlSuccess;

    default:
        return ScsiAdapterControlUnsuccessful;
    }
}

VOID HdxHwFreeAdapterResources(PVOID DeviceExtension)
{
    PHDX_ADAPTER_EXTENSION Ext = (PHDX_ADAPTER_EXTENSION)DeviceExtension;
    PVOID buffer;

    if (Ext == NULL) {
        return;
    }
    buffer = Ext->RequestBuffer;
    Ext->RequestBuffer = NULL;
    if (buffer != NULL) {
        (VOID)StorPortFreePool(Ext, buffer);
    }
}

VOID HdxHwProcessServiceRequest(PVOID DeviceExtension, PVOID Irp)
{
    PHDX_ADAPTER_EXTENSION Ext = (PHDX_ADAPTER_EXTENSION)DeviceExtension;
    PIRP irp = (PIRP)Irp;
    PIO_STACK_LOCATION stack;

    if (irp == NULL) {
        return;
    }
    if (Ext == NULL) {
        irp->IoStatus.Status = STATUS_INVALID_DEVICE_REQUEST;
        irp->IoStatus.Information = 0;
        return;
    }
    stack = IoGetCurrentIrpStackLocation(irp);
    if (stack->Parameters.DeviceIoControl.IoControlCode != HDX_SERVICE_IOCTL) {
        irp->IoStatus.Status = STATUS_INVALID_DEVICE_REQUEST;
        irp->IoStatus.Information = 0;
        StorPortCompleteServiceIrp(Ext, irp);
        return;
    }
    HdxProcessServiceIrp(Ext, irp);
}

VOID HdxHwCompleteServiceIrp(PVOID DeviceExtension)
{
    /*
     * Service requests complete synchronously in HdxHwProcessServiceRequest,
     * so there is never an outstanding service IRP to cancel here.
     */
    UNREFERENCED_PARAMETER(DeviceExtension);
}
