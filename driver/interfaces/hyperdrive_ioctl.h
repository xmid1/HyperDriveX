/*
 * HyperDrive X driver/service control ABI v1.
 *
 * HyperDriveVmd is a Storport virtual miniport and does not create its own
 * control device: Storport owns DriverObject->MajorFunction and forwards
 * IOCTL_MINIPORT_PROCESS_SERVICE_IRP to the miniport's HwProcessServiceRequest
 * callback. User mode locates the root-enumerated adapter device by its
 * hardware ID (ROOT\HYPERDRIVEVMD), opens the device's
 * "\\?\GLOBALROOT\Device\..." path, and sends IOCTL_MINIPORT_PROCESS_SERVICE_IRP
 * (HDX_SERVICE_IOCTL) with the following METHOD_BUFFERED framing:
 *
 *     request  = HDX_IOCTL_ENVELOPE (16 bytes) + command payload
 *     response = HDX_IOCTL_ENVELOPE (16 bytes) + response payload
 *
 * The response envelope echoes `command`, sets `abi_version` to 1 and
 * describes the response payload. The driver holds a bounded FIFO queue of
 * up to HDX_DRIVER_QUEUE_DEPTH SCSI requests (advertised through
 * HDX_CAP_MULTI_QUEUE and max_inflight in HDX_VERSION_INFO).
 * GET_PENDING_REQUEST completes with STATUS_SUCCESS and Information = 0 when
 * there is no pending request; otherwise its response payload is one complete
 * request packet. A second concurrent GET_PENDING_REQUEST while one delivery
 * is in progress completes with STATUS_DEVICE_BUSY (zero bytes transferred);
 * COMPLETE_REQUEST only matches a request that was actually delivered.
 *
 * This header is shared by the Storport virtual miniport driver and the
 * Windows user-mode service. It must stay byte-for-byte layout-compatible with
 * shared/windows-abi/src/lib.rs. All fields are explicitly little-endian on
 * the wire; x64/ARM64 Windows is little-endian, and the Rust side encodes and
 * decodes explicitly.
 */
#ifndef HYPERDRIVE_IOCTL_H
#define HYPERDRIVE_IOCTL_H

#ifdef __cplusplus
extern "C" {
#endif

#define HDX_ABI_VERSION 1u
#define HDX_DRIVER_VERSION_MAJOR 0u
#define HDX_DRIVER_VERSION_MINOR 3u
#define HDX_DRIVER_VERSION_PATCH 0u

/*
 * IOCTL_MINIPORT_PROCESS_SERVICE_IRP = CTL_CODE(FILE_DEVICE_CONTROLLER,
 *     0x040E, METHOD_BUFFERED, FILE_READ_DATA | FILE_WRITE_DATA)
 * = 0x0004D038.
 */
#define HDX_FILE_DEVICE_CONTROLLER 4u
#define HDX_IOCTL_SERVICE_FUNCTION 0x040Eu
#define HDX_FILE_READ_WRITE_ACCESS 3u
#ifndef CTL_CODE
#define HDX_CTL_CODE(DeviceType, Function, Method, Access) \
    (((DeviceType) << 16) | ((Access) << 14) | ((Function) << 2) | (Method))
#else
#define HDX_CTL_CODE(DeviceType, Function, Method, Access) \
    CTL_CODE(DeviceType, Function, Method, Access)
#endif
#define HDX_SERVICE_IOCTL \
    HDX_CTL_CODE(HDX_FILE_DEVICE_CONTROLLER, HDX_IOCTL_SERVICE_FUNCTION, 0u, HDX_FILE_READ_WRITE_ACCESS)

/* Root-enumerated device identity (matched case-insensitively). */
#define HDX_HARDWARE_ID L"ROOT\\HYPERDRIVEVMD"
#define HDX_HARDWARE_ID_ANSI "ROOT\\HYPERDRIVEVMD"
#define HDX_GLOBALROOT_PREFIX L"\\\\?\\GLOBALROOT"

/* Request envelope commands. */
#define HDX_CMD_GET_VERSION 1u
#define HDX_CMD_GET_PENDING_REQUEST 2u
#define HDX_CMD_COMPLETE_REQUEST 3u
#define HDX_CMD_QUERY_DEVICE_STATE 4u
#define HDX_CMD_CONFIGURE_DEVICE 5u

#define HDX_SUPPORTED_BLOCK_SIZE 4096u
#define HDX_MAX_REQUEST_BLOCKS 256u
/* Maximum SCSI requests the driver tracks concurrently (FIFO order). */
#define HDX_DRIVER_QUEUE_DEPTH 64u
#define HDX_MAX_REQUEST_DATA_BYTES (HDX_MAX_REQUEST_BLOCKS * HDX_SUPPORTED_BLOCK_SIZE)
#define HDX_PACKET_HEADER_SIZE 64u
#define HDX_MAX_PACKET_SIZE (HDX_PACKET_HEADER_SIZE + HDX_MAX_REQUEST_DATA_BYTES)
#define HDX_IOCTL_ENVELOPE_SIZE 16u
/* Output buffer size for HDX_CMD_GET_PENDING_REQUEST (envelope + max packet). */
#define HDX_GET_REQUEST_BUFFER_SIZE (HDX_IOCTL_ENVELOPE_SIZE + HDX_MAX_PACKET_SIZE)

#define HDX_OP_READ 1u
#define HDX_OP_WRITE 2u
#define HDX_OP_FLUSH 3u
#define HDX_OP_UNMAP 4u

#define HDX_REQ_FLAG_FUA 0x00000001u

#define HDX_CAP_FLUSH 0x00000001u
#define HDX_CAP_UNMAP 0x00000002u
#define HDX_CAP_CONFIGURE 0x00000004u
/* Driver queues multiple SCSI requests (max_inflight > 1, FIFO delivery). */
#define HDX_CAP_MULTI_QUEUE 0x00000008u
#define HDX_CAPABILITIES \
    (HDX_CAP_FLUSH | HDX_CAP_UNMAP | HDX_CAP_CONFIGURE | HDX_CAP_MULTI_QUEUE)

#define HDX_CONFIG_FLAG_READ_ONLY 0x00000001u

#define HDX_STATUS_SUCCESS 0u
#define HDX_STATUS_INVALID_REQUEST 1u
#define HDX_STATUS_IO_ERROR 2u
#define HDX_STATUS_TIMEOUT 3u
#define HDX_STATUS_NOT_CONNECTED 4u
#define HDX_STATUS_OUT_OF_RANGE 5u
#define HDX_STATUS_UNSUPPORTED 6u
#define HDX_STATUS_CANCELLED 7u
#define HDX_STATUS_BUSY 8u
#define HDX_STATUS_INTERNAL 9u
#define HDX_STATUS_BUFFER_TOO_SMALL 10u

#define HDX_VENDOR_ID "HyperDrv"
#define HDX_PRODUCT_ID "X Virtual Disk  "

/* Structure sizes fixed by ABI v1. */
#define HDX_VERSION_INFO_SIZE 40u
#define HDX_REQUEST_HEADER_SIZE 64u
#define HDX_COMPLETION_HEADER_SIZE 64u
#define HDX_DEVICE_CONFIG_SIZE 112u
#define HDX_DEVICE_STATE_SIZE 64u

#pragma pack(push, 1)

typedef struct _HDX_IOCTL_ENVELOPE {
    unsigned int size;        /* total envelope + payload bytes */
    unsigned int abi_version; /* HDX_ABI_VERSION */
    unsigned int command;     /* HDX_CMD_* */
    unsigned int payload_len; /* size - HDX_IOCTL_ENVELOPE_SIZE */
} HDX_IOCTL_ENVELOPE, *PHDX_IOCTL_ENVELOPE;

typedef struct _HDX_VERSION_INFO {
    unsigned int abi_version;          /* offset 0 */
    unsigned short driver_version_major; /* offset 4 */
    unsigned short driver_version_minor; /* offset 6 */
    unsigned short driver_version_patch; /* offset 8 */
    unsigned short max_request_blocks;   /* offset 10 */
    unsigned int block_size;           /* offset 12 */
    unsigned int max_inflight;         /* offset 16 */
    unsigned int capabilities;         /* offset 20 */
    unsigned int reserved[4];          /* offset 24 */
} HDX_VERSION_INFO, *PHDX_VERSION_INFO;

typedef struct _HDX_REQUEST_HEADER {
    unsigned int abi_version;   /* offset 0 */
    unsigned int header_size;   /* offset 4 */
    unsigned int total_size;    /* offset 8 */
    unsigned int request_id;    /* offset 12 */
    unsigned int opcode;        /* offset 16 */
    unsigned int flags;         /* offset 20 */
    unsigned long long lba;     /* offset 24 */
    unsigned int block_count;   /* offset 32 */
    unsigned int block_size;    /* offset 36 */
    unsigned int payload_len;   /* offset 40 */
    unsigned int reserved0;     /* offset 44 */
    unsigned long long reserved1; /* offset 48 */
    unsigned long long reserved2; /* offset 56 */
} HDX_REQUEST_HEADER, *PHDX_REQUEST_HEADER;

typedef struct _HDX_COMPLETION_HEADER {
    unsigned int abi_version;   /* offset 0 */
    unsigned int header_size;   /* offset 4 */
    unsigned int total_size;    /* offset 8 */
    unsigned int request_id;    /* offset 12 */
    unsigned int status;        /* offset 16 */
    unsigned int block_count;   /* offset 20 */
    unsigned int payload_len;   /* offset 24 */
    unsigned int reserved0;     /* offset 28 */
    unsigned long long lba;     /* offset 32 */
    unsigned long long committed_sequence; /* offset 40 */
    unsigned long long reserved1; /* offset 48 */
    unsigned long long reserved2; /* offset 56 */
} HDX_COMPLETION_HEADER, *PHDX_COMPLETION_HEADER;

typedef struct _HDX_DEVICE_CONFIG {
    unsigned int abi_version;     /* offset 0 */
    unsigned int header_size;     /* offset 4 */
    unsigned int block_size;      /* offset 8 */
    unsigned int flags;           /* offset 12 */
    unsigned long long capacity_blocks; /* offset 16 */
    unsigned char vendor[16];     /* offset 24 */
    unsigned char product[32];    /* offset 40 */
    unsigned char serial[32];     /* offset 72 */
    unsigned int reserved[2];     /* offset 104 */
} HDX_DEVICE_CONFIG, *PHDX_DEVICE_CONFIG;

typedef struct _HDX_DEVICE_STATE {
    unsigned int abi_version;   /* offset 0 */
    unsigned int header_size;   /* offset 4 */
    unsigned int block_size;    /* offset 8 */
    unsigned int flags;         /* offset 12 */
    unsigned long long capacity_blocks; /* offset 16 */
    unsigned int queue_depth;   /* offset 24 */
    unsigned int in_flight;     /* offset 28 */
    unsigned long long completed_requests; /* offset 32 */
    unsigned long long failed_requests;    /* offset 40 */
    unsigned int reserved0;     /* offset 48 */
    unsigned int reserved1;     /* offset 52 */
    unsigned long long reserved2; /* offset 56 */
} HDX_DEVICE_STATE, *PHDX_DEVICE_STATE;

#pragma pack(pop)

#if defined(_MSC_VER)
typedef char hdx_assert_envelope_size[(sizeof(HDX_IOCTL_ENVELOPE) == HDX_IOCTL_ENVELOPE_SIZE) ? 1 : -1];
typedef char hdx_assert_version_size[(sizeof(HDX_VERSION_INFO) == HDX_VERSION_INFO_SIZE) ? 1 : -1];
typedef char hdx_assert_request_size[(sizeof(HDX_REQUEST_HEADER) == HDX_REQUEST_HEADER_SIZE) ? 1 : -1];
typedef char hdx_assert_completion_size[(sizeof(HDX_COMPLETION_HEADER) == HDX_COMPLETION_HEADER_SIZE) ? 1 : -1];
typedef char hdx_assert_config_size[(sizeof(HDX_DEVICE_CONFIG) == HDX_DEVICE_CONFIG_SIZE) ? 1 : -1];
typedef char hdx_assert_state_size[(sizeof(HDX_DEVICE_STATE) == HDX_DEVICE_STATE_SIZE) ? 1 : -1];
#else
_Static_assert(sizeof(HDX_IOCTL_ENVELOPE) == HDX_IOCTL_ENVELOPE_SIZE, "HDX_IOCTL_ENVELOPE size");
_Static_assert(sizeof(HDX_VERSION_INFO) == HDX_VERSION_INFO_SIZE, "HDX_VERSION_INFO size");
_Static_assert(sizeof(HDX_REQUEST_HEADER) == HDX_REQUEST_HEADER_SIZE, "HDX_REQUEST_HEADER size");
_Static_assert(sizeof(HDX_COMPLETION_HEADER) == HDX_COMPLETION_HEADER_SIZE, "HDX_COMPLETION_HEADER size");
_Static_assert(sizeof(HDX_DEVICE_CONFIG) == HDX_DEVICE_CONFIG_SIZE, "HDX_DEVICE_CONFIG size");
_Static_assert(sizeof(HDX_DEVICE_STATE) == HDX_DEVICE_STATE_SIZE, "HDX_DEVICE_STATE size");
#endif

#ifdef __cplusplus
}
#endif

#endif /* HYPERDRIVE_IOCTL_H */
