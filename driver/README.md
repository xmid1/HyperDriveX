# HyperDrive Windows Virtual Disk Driver (`HyperDriveVmd`)

Status: **SOURCE AND PACKAGE WRITTEN; UNVERIFIED.** All driver source, ABI
headers, INF/project files, and install scripts exist in this repository, but
none of the following has happened yet:

- no compile/link against real WDK headers and `storport.lib`;
- no Inf2Cat/catalog generation, no signing;
- no `pnputil`/`UpdateDriverForPlugAndPlayDevices` install on any machine;
- no VM boot, Disk Management appearance, partition/NTFS format, I/O, flush,
  timeout, reset, or Driver Verifier run.

The only checks performed on this host (which has MSVC 14.44 but no WDK kernel
headers and no admin rights) were:

- `cl.exe /nologo /c /W4 /WX /TC` over `virtual_disk/driver.c`,
  `virtual_disk/scsi.c`, and `virtual_disk/service.c` against hand-written stub
  WDK headers — syntax/warning check only, **not** a WDK build;
- a host-side state-machine harness linked from the same three `.c` files and
  stub Storport primitives (temporary directory, outside the repository): 327
  checks covering DriverEntry flags, version/config/state IOCTL framing,
  FIFO delivery across the 64-slot queue, delivery-time WRITE payload copy,
  out-of-order/stale completions, queue-full `BUSY`, reset/abort during
  delivery, malformed completion rejection, and small output buffers;
- PowerShell parse checks and non-admin guard runs of the PowerShell scripts.

## Layout

```text
interfaces/hyperdrive_ioctl.h     Versioned IOCTL ABI header (shared with Rust)
virtual_disk/hyperdrive_vmd.h     Internal miniport definitions
virtual_disk/driver.c             DriverEntry, FindAdapter, Initialize, PnP/control callbacks
virtual_disk/scsi.c               HwStartIo, SCSI command handling, pending queue
virtual_disk/service.c            Service IRP channel and ABI command handlers
HyperDriveVmd.sln / .vcxproj / .Common.props   WDK project files
HyperDriveVmd.inf                 Root-enumerated SCSIAdapter INF
build-driver.ps1                  Builds package in a WDK-equipped environment
sign-driver-test.ps1              Disposable-VM test code-signing helper
install-driver.ps1                Installs INF + creates/binds root device
uninstall-driver.ps1              Removes device and staged package
vm-test-plan.md                   Manual VM safety + test matrix
```

## What the driver implements

- Single-LUN Storport virtual miniport (`ROOT\HYPERDRIVEVMD`, service and INF
  name `HyperDriveVmd`, version 0.3.0), 4096-byte logical blocks, read-only or
  read/write configuration, capacity supplied by the user-mode service through
  `CONFIGURE_DEVICE`.
- Win8+ `HW_INITIALIZATION_DATA` setup (`STOR_FEATURE_VIRTUAL_MINIPORT`,
  no I/O port, `SRB_TYPE_FLAG_SCSI_REQUEST_BLOCK`, `ADDRESS_TYPE_FLAG_BTL8`,
  `AlignmentMask=FILE_LONG_ALIGNMENT`, `MapBuffers=STOR_MAP_ALL_BUFFERS_INCLUDING_READ_WRITE`,
  `MaximumTransferLength=1 MiB`, `NumberOfPhysicalBreaks=256`,
  `MultipleRequestPerLu=TRUE`, queue depth 64 via
  `StorPortSetDeviceQueueDepth`).
- Synchronous SCSI handling for `TEST UNIT READY`, `REQUEST SENSE`, `INQUIRY`
  (standard + VPD pages), `READ CAPACITY(10/16)`, `MODE SENSE(6/10)`,
  `START STOP UNIT`, `REPORT LUNS`, `VERIFY(6/10/12/16)`, and abort/reset
  handling. `READ/WRITE(6/10/12/16)`, `SYNCHRONIZE CACHE(10/16)`, and `UNMAP`
  are queued in a bounded 64-slot FIFO (`HDX_DRIVER_QUEUE_DEPTH`) and
  completed asynchronously from the service IRP handler; a 65th queued request
  is completed immediately with `SRB_STATUS_BUSY`. Read/write and unmap are
  rejected when unconfigured, read-only, out of range, not block aligned, or
  larger than 256 blocks (`HDX_MAX_REQUEST_BLOCKS`).
- No custom control device. The service opens the adapter's device object via
  `\\?\GLOBALROOT` + `SPDRP_PHYSICAL_DEVICE_OBJECT_NAME` and sends
  `IOCTL_MINIPORT_PROCESS_SERVICE_IRP` (`HDX_SERVICE_IOCTL = 0x0004D038`).
  Storport calls `HwProcessServiceRequest`; the miniport handles one envelope
  synchronously and completes the IRP with `StorPortCompleteServiceIrp`.
- ABI v1 envelope: 16-byte little-endian `{size, abi_version = 1, command,
  payload_len}` + payload, commands `GET_VERSION` (1), `GET_PENDING_REQUEST`
  (2), `COMPLETE_REQUEST` (3), `QUERY_DEVICE_STATE` (4), `CONFIGURE_DEVICE` (5).
  Response rules, validation, SCSI sense mapping, and request completion
  semantics are specified in `../docs/DRIVER_DESIGN.md` and mirrored in
  `shared/windows-abi`.
- The kernel never performs network, TLS, encryption, journaling, or file I/O.

Known limits of this driver implementation: 64-slot FIFO queue (no
shared-memory ring or per-CPU submission queues), WRITE payload is copied by
the driver into its packet buffer at delivery time, only 4 KiB logical sectors
are supported, no power-policy queueing beyond completing flush/power SRBs, and
none of it has run on a real Windows storage stack.

## Build and test (disposable Windows 11 VM only)

Follow `vm-test-plan.md`. In summary, on a disposable VM with VS 2022 C++
workload + matching Windows SDK/WDK:

```powershell
# Elevated PowerShell in the repo root
.\driver\build-driver.ps1            # MSBuild + Inf2Cat -> artifacts\driver\Release\x64\HyperDriveVmd
.\driver\sign-driver-test.ps1        # test cert in LocalMachine store, signs .cat
.\driver\install-driver.ps1          # pnputil + root device creation/bind
```

Never install this unsigned/test-signed driver on a primary Windows machine and
never disable Secure Boot or driver signature enforcement on one. Production
distribution requires a Microsoft-signed package (attestation/HLK), which does
not exist yet.

See [../docs/DRIVER_DESIGN.md](../docs/DRIVER_DESIGN.md) for architecture, ABI,
and test matrix, and `interfaces/hyperdrive_ioctl.h` for wire constants.
