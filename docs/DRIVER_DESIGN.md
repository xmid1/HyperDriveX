# HyperDrive Virtual Storage Driver (`HyperDriveVmd`) — Design

Status: **SOURCE AND PACKAGE WRITTEN; BUILD, SIGN, INSTALL AND VM TESTS
UNVERIFIED.** The miniport C source, ABI header, INF, WDK project files, and
PowerShell build/sign/install scripts exist in `driver/`. None of the following
has been executed yet:

- compile/link against real WDK headers and `storport.lib`;
- catalog generation (Inf2Cat) and signing;
- `pnputil` / `UpdateDriverForPlugAndPlayDevicesW` driver installation;
- root device creation and bind to `HyperDriveVmd`;
- any SCSI command, IOCTL exchange, or disk operation on a real Windows storage
  stack (no Disk Management entry, partition, NTFS format, mount, flush, or VM
  run).

The only checks run so far are described in section 10. Nothing in this document
is evidence that the driver loads or works.

Date: 2026-12-18

Later-pass note (2026-12-20): the original 2026-12-18 status above is kept as
written. A disposable Windows 11 VM has since completed a clean unsigned
Release|x64 WDK build/package pass (`HyperDriveVmd.sys`, stamped `.inf`, and
Inf2Cat-generated `.cat`), and an inspection pass captured `dumpbin`
headers/imports plus `Get-AuthenticodeSignature` (`NotSigned`) for the
unchanged artifacts (`TEST_RESULTS.md` sections 10.4 and 10.5). Catalog/test
signing, Secure Boot changes, driver installation, Driver Verifier, and
runtime tests remain unperformed.

Further later-pass note (2026-12-21): in the disposable Azure-hosted test VM,
Secure Boot was disabled in Azure (still `Trusted launch`), test signing was
enabled, and the catalog was test-signed and `signtool verify /pa /v`
succeeded with disposable cert thumbprint
`6757CFE95F9512E6A6348F3A19DA8F1EEC489F78` (`TEST_RESULTS.md` sections 10.9
and 10.10). Driver installation, Driver Verifier, and runtime tests remain
unperformed; this is not production signing.

Third later-pass note (2026-12-30): `HyperDriveVmd` 0.3.0 was installed and
exercised on the disposable VM through the real Windows storage stack, where
TRIM failed with `StorageWMI 43022` because the driver advertised neither SCSI
VPD page `0xB2` nor `READ CAPACITY(16)` LBPME/LBPRZ. Commit `10749dd` fixed
that and bumped the driver/ABI/INF to 0.3.1. The 0.3.1 package built cleanly
with WDK `10.0.26100.0`, was test-signed only (thumbprint
`76DF2EA267FA305341397C93C45F47F2EB91272D`), loaded as `oem14.inf` after a clean
reboot, served a persistent 10 GiB GPT/NTFS disk, and passed real
ReTrim/UNMAP, post-trim I/O, `chkdsk /scan`, and concurrent-copy hash checks
against the test-only simulator backend (`TEST_RESULTS.md` sections 10.26 and
10.27). Production signing, Driver Verifier, hard power-cut durability,
mid-I/O disconnect/cancel/saturation, and uninstall/reinstall cleanup remain
unperformed.

## 1. Objective

Expose the HyperDrive-backed image as a real Windows block device so that:

- Device Manager and Disk Management discover it as a SCSI disk;
- Windows can create an MBR/GPT partition and format it with NTFS;
- the volume can be mounted, read, written, flushed, dismounted, and removed;
- normal applications use it through the standard storage stack.

It is not a filesystem proxy. WinFsp and similar user-mode filesystems are
rejected because they do not provide a block device.

## 2. Selected architecture

**Storport virtual miniport (VMiniport) + user-mode Rust service.** The kernel
component is deliberately small; all protocol, TLS, caching, encryption,
journaling, recovery, and Android communication stay in `hyperdrive-service.exe`.

```text
Windows applications
        |
NTFS -> volume manager -> disk class driver
        |
Storport port driver (storport.sys)
        |  SRBs
        v
HyperDriveVmd.sys  (Storport virtual miniport, single LUN)
        |  IOCTL_MINIPORT_PROCESS_SERVICE_IRP  (HDX_IOCTL_ENVELOPE)
        v
hyperdrive-service.exe  (user mode)
  driver_bridge.rs: validates ABI packets, maps them to HDP operations over
  the pinned TLS 1.3 connection (or a mock backend in tests)
        |
TLS 1.3 + HDP -> Android HDP server -> block store
```

The kernel driver never performs network, TLS, encryption, journaling, file, or
Android operations, and never blocks waiting for Android. It owns no control
device; Storport owns the adapter's device object and forwards service IRPs to
the miniport (`HwProcessServiceRequest`).

References for the virtual-miniport model:

- <https://learn.microsoft.com/en-us/windows-hardware/drivers/storage/overview-of-storage-virtual-miniport-drivers>
- <https://learn.microsoft.com/en-us/windows-hardware/drivers/storage/initialization-of-storage-virtual-miniport-drivers>
- <https://learn.microsoft.com/en-us/windows-hardware/drivers/ddi/storport/ns-storport-_hw_initialization_data-r1>
- <https://learn.microsoft.com/en-us/windows-hardware/drivers/install/kernel-mode-code-signing-policy--windows-vista-and-later->

Rejected alternatives for the kernel component: WinFsp (not a block device),
direct kernel network/TLS (expands attack surface and violates "smallest kernel
component"), and a filter driver over a physical disk (forbidden; risks user
disks). A user-mode iSCSI target is not part of this driver: it is implemented
separately in `windows/iscsi` as an optional alternative disk path (loopback
only, unauthenticated, no kernel driver or test-signing; see
`ISCSI_TARGET.md`), not a substitute for the driver design described here.

## 3. Source layout

```text
driver/
  interfaces/hyperdrive_ioctl.h      ABI v1 wire layout; mirrors shared/windows-abi
  virtual_disk/hyperdrive_vmd.h      internal types (adapter extension, 64-slot queue table)
  virtual_disk/driver.c              DriverEntry, FindAdapter, Initialize, PnP/control callbacks
  virtual_disk/scsi.c                HwStartIo, SCSI command handlers, queue slot state machine
  virtual_disk/service.c             service IRP entry point and ABI command handlers
  HyperDriveVmd.inf                  root-enumerated SCSIAdapter package
  HyperDriveVmd.vcxproj / .Common.props / .sln   WDK MSBuild project
  build-driver.ps1                   builds WDK project + Inf2Cat into artifacts\driver
  sign-driver-test.ps1               disposable-VM test code-signing helper
  install-driver.ps1                 pnputil + root device creation/bind
  uninstall-driver.ps1               removes device and staged package
  vm-test-plan.md                    manual VM safety and test matrix
```

`shared/windows-abi` is the Rust mirror of the ABI header. Unit tests there
check structure sizes, envelope framing, packet validation, and the IOCTL code.

## 4. Device model

- Single LUN: bus 0, target 0, LUN 0; 1 bus, 1 target, 1 LUN.
- Logical block size: **4096 bytes only** (`HDX_SUPPORTED_BLOCK_SIZE`). There is
  no 512-byte compatibility mode.
- Capacity, vendor, product, and serial are supplied at runtime by the service
  through `HDX_CMD_CONFIGURE_DEVICE`; until configured, media-changing commands
  report NOT READY.
- Default identity before configuration: vendor `HyperDrv`, product
  `X Virtual Disk`, serial `HDX-VMD-00000001`; `CONFIGURE_DEVICE` replaces them.
- Read-only flag comes from `HDX_CONFIG_FLAG_READ_ONLY` in `CONFIGURE_DEVICE`.
- Maximum transfer: 1 MiB per request (`HDX_MAX_REQUEST_BLOCKS = 256` blocks of
  4 KiB).
- Queue depth is **64** (`HDX_DRIVER_QUEUE_DEPTH`, advertised through
  `HDX_CAP_MULTI_QUEUE` and `max_inflight`): the miniport tracks up to 64
  concurrent SCSI requests in a bounded FIFO slot table. This is a modest
  pipelining improvement over the first single-entry design, not a performance
  claim; the real throughput ceiling depends on the service bridge and link.
  A 65th queued request is rejected immediately with `SRB_STATUS_BUSY`.

### 4.1 `HW_INITIALIZATION_DATA` (Windows 8+ virtual miniport)

`DriverEntry` zeroes the structure and assigns fields explicitly:

- `HwInitializationDataSize`, `AdapterInterfaceType = Internal`
- `HwInitialize`, `HwStartIo`, `HwFindAdapter`, `HwResetBus`,
  `HwAdapterControl`, `HwFreeAdapterResources`, `HwProcessServiceRequest`,
  `HwCompleteServiceIrp` (`HwBuildIo` is left null for a VMiniport)
- `FeatureSupport = STOR_FEATURE_VIRTUAL_MINIPORT |
  STOR_FEATURE_ADAPTER_NOT_REQUIRE_IO_PORT`
- `SrbTypeFlags = SRB_TYPE_FLAG_SCSI_REQUEST_BLOCK`,
  `AddressTypeFlags = ADDRESS_TYPE_FLAG_BTL8`
- `MapBuffers = STOR_MAP_ALL_BUFFERS_INCLUDING_READ_WRITE`,
  `NeedPhysicalAddresses = FALSE`
- `TaggedQueuing = FALSE`, `MultipleRequestPerLu = TRUE`, `AutoRequestSense = TRUE`
- `DeviceExtensionSize = sizeof(HDX_ADAPTER_EXTENSION)`

`HwFindAdapter` sets `VirtualDevice = TRUE`, `ScatterGather = TRUE`,
`Master = TRUE`, `CachesData = FALSE`, `MaximumTransferLength = 1 MiB`,
`NumberOfPhysicalBreaks = 256`, `AlignmentMask = FILE_LONG_ALIGNMENT`,
`SynchronizationModel = StorSynchronizeFullDuplex`, `WmiDataProvider = FALSE`,
and allocates the driver-owned request packet buffer
(`HDX_MAX_PACKET_SIZE = 64 + 1 MiB`). `HwInitialize` calls
`StorPortSetDeviceQueueDepth(..., 64)` (`Ext->QueueDepth = HDX_DRIVER_QUEUE_DEPTH`);
failure of that advisory call does not fail initialization.

`HwAdapterControl` accepts `ScsiQuerySupportedControlTypes`,
`ScsiStopAdapter` (sets an atomic `Stopping` flag only, because it may be called
at DIRQL), and `ScsiRestartAdapter`. `HwFreeAdapterResources` frees the request
buffer.

## 5. SCSI behaviour (`scsi.c`)

`HwStartIo` validates path/target/LUN (only 0/0/0), direction, and CDB length,
then dispatches.

### 5.1 Synchronous commands

Handled immediately in `HwStartIo` from cached geometry and sense data:

- `TEST UNIT READY`
- `REQUEST SENSE`
- `INQUIRY`: standard (36 bytes) and VPD pages `0x00` (supported pages),
  `0x80` (serial number), `0xB0` (block limits), and (since 0.3.1) `0xB2`
  (logical block provisioning; LBPU + LBPRZ + thin provisioning). VPD `0x00`
  lists `[0x00, 0x80, 0xB0, 0xB2]`; the `0xB2` response is
  `00 B2 0004 00 84 02 00`. The 0.3.0 build omitted `0xB2`, and 0.3.1 added it
  in `10749dd` after real-stack TRIM failed with `StorageWMI 43022`.
- `READ CAPACITY(10)` and `READ CAPACITY(16)`: since 0.3.1, byte 14 of the
  `READ CAPACITY(16)` response is `0xC0` (LBPME + LBPRZ) so Windows treats the
  LUN as thin-provisioned and issues SCSI UNMAP/volume retrim.
- `MODE SENSE(6)` and `MODE SENSE(10)`: caching page, all pages, and device-
  specific read-only bit
- `START STOP UNIT`
- `REPORT LUNS`
- `VERIFY(6/10/12/16)` (range-checked, no data movement)

Errors use fixed-format sense data (current error, sense key, ASC/ASCQ) when the
SRB allows autosense, otherwise `SRB_STATUS_ERROR`.

### 5.2 Asynchronous (queued) commands

Converted into queued slots in the bounded 64-entry FIFO table (`HDX_DRIVER_QUEUE_DEPTH`):

- `READ(6/10/12/16)`
- `WRITE(6/10/12/16)`
- `SYNCHRONIZE CACHE(10/16)`
- `UNMAP`

Validation before queueing: device must be configured; writes/unmap require
read-write mode; LBA range must not overflow and must fit capacity; length must
be block aligned; transfer must be 1..=256 blocks; only `WRITE` may carry the FUA
flag. Rejections map to standard sense codes (NOT READY/medium not present,
DATA PROTECT/write protect, ILLEGAL REQUEST/invalid field in CDB or parameter
list, ILLEGAL REQUEST/LBA out of range). Queued slots are allocated a
monotonically increasing nonzero `request_id` (skipping 0 and any ID still
active) and a FIFO `QueueOrder`; when all 64 slots are occupied the SRB is
completed immediately with `SRB_STATUS_BUSY` and `DataTransferLength = 0`.

Each slot is in one of four states: `EMPTY`, `QUEUED` (waiting for
`GET_PENDING_REQUEST`), `DELIVERING` (a single `GET_PENDING_REQUEST` is currently
building/copying the packet; guarded by `DeliveryBusy`) or `DELIVERED` (handed
to user mode; matched by `COMPLETE_REQUEST` on `request_id`). `HwStartIo` does
not copy WRITE data: the payload is read with `StorPortGetSystemAddress` at
PASSIVE_LEVEL when the request is delivered, then the request header and data
are copied into the driver-owned packet buffer and returned. READ data is
copied into the SRB buffer only after the completion packet is validated.

Cancel, abort, and reset scan all 64 slots and complete claimed SRBs outside the
spin lock one at a time with `SRB_STATUS_ABORTED` or `SRB_STATUS_BUS_RESET`
(counting them as completed+failed); a `DELIVERING` slot is only flagged with
`CancelPending`/`CancelStatus` and `GET_PENDING_REQUEST` resolves it by
completing the SRB and returning no packet. Delivered/queued slots claimed by
cancel are removed; a subsequent stale `COMPLETE_REQUEST` is acknowledged and
ignored. Abort of an SRB that is no longer active returns
`SRB_STATUS_ABORT_FAILED`.

## 6. Kernel/service control channel

There is no custom control device. User mode:

1. enumerates the root-enumerated adapter device for hardware ID
   `ROOT\HYPERDRIVEVMD` (via SetupAPI) and obtains its
   `SPDRP_PHYSICAL_DEVICE_OBJECT_NAME`;
2. opens `\\?\GLOBALROOT` + that name;
3. sends `IOCTL_MINIPORT_PROCESS_SERVICE_IRP`
   (`CTL_CODE(FILE_DEVICE_CONTROLLER=4, 0x040E, METHOD_BUFFERED,
   FILE_READ_DATA|FILE_WRITE_DATA)` = **`0x0004D038`**, `HDX_SERVICE_IOCTL`).

Storport routes the IRP to `HdxHwProcessServiceRequest` at PASSIVE_LEVEL. The
miniport handles one envelope synchronously and calls
`StorPortCompleteServiceIrp` before returning; `HwCompleteServiceIrp` is a no-op
because no service IRP is left outstanding.

### 6.1 ABI v1 envelope and commands

All fields are little-endian on the wire:

```text
HDX_IOCTL_ENVELOPE (16 bytes)
  u32 size          total envelope + payload bytes
  u32 abi_version   must be 1
  u32 command       1..=5
  u32 payload_len   size - 16
```

| Command | Value | Request payload | Response payload |
| --- | ---: | --- | --- |
| `HDX_CMD_GET_VERSION` | 1 | none | 40-byte `HDX_VERSION_INFO` |
| `HDX_CMD_GET_PENDING_REQUEST` | 2 | none | 64-byte completion header or one request packet (64 + 0..1 MiB) |
| `HDX_CMD_COMPLETE_REQUEST` | 3 | 64 + 0..1 MiB completion packet | none (16-byte envelope) |
| `HDX_CMD_QUERY_DEVICE_STATE` | 4 | none | 64-byte `HDX_DEVICE_STATE` |
| `HDX_CMD_CONFIGURE_DEVICE` | 5 | 112-byte `HDX_DEVICE_CONFIG` | none (16-byte envelope) |

Responses write a 16-byte envelope (`size = 16 + payload_len`,
`abi_version = 1`, echoed `command`) followed by the payload. The service
allocates `HDX_GET_REQUEST_BUFFER_SIZE = 16 + 64 + 1 MiB = 1,048,656` bytes for
`GET_PENDING_REQUEST`.

**`GET_VERSION`** returns `HDX_VERSION_INFO` (size 40): `abi_version = 1`,
driver version `0.3.1` (0.3.0 before `10749dd`), `max_request_blocks = 256`,
`block_size = 4096`, `max_inflight = 64`,
`capabilities = FLUSH | UNMAP | CONFIGURE | MULTI_QUEUE` (`0x0F`), reserved
zeros. Nonzero request payload is rejected.

**`QUERY_DEVICE_STATE`** returns `HDX_DEVICE_STATE` (size 64, header size 64):
`block_size`, `flags` (read-only bit), `capacity_blocks`, `queue_depth` (64),
`in_flight` (number of non-empty slots, 0..=64), `completed_requests`,
`failed_requests`, reserved zeros.

**`CONFIGURE_DEVICE`** accepts exactly a 112-byte `HDX_DEVICE_CONFIG`:
`abi_version = 1`, `header_size = 112`, `block_size = 4096`, flags only
read-only, nonzero capacity, nonzero serial (after trimming trailing NUL/space).
It updates geometry/identity under the adapter spin lock, returns the 16-byte
envelope, and calls `StorPortNotification(BusChangeDetected, Ext, 0)` outside
the lock so Storport re-reads INQUIRY/READ CAPACITY/MODE SENSE/readiness.

**`GET_PENDING_REQUEST`**:
- Nonzero request payload -> `STATUS_INVALID_PARAMETER`.
- A concurrent delivery (`DeliveryBusy != 0`) -> `STATUS_DEVICE_BUSY` with
  zero bytes transferred (the service sends one request at a time).
- No queued slot -> `STATUS_SUCCESS` with **`Information = 0`** (no bytes
  written); delivered-but-uncompleted slots are not re-delivered.
- Otherwise the oldest `QUEUED` slot (smallest `QueueOrder`, FIFO) is moved to
  `DELIVERING`, the packet is built outside the spin lock (including the WRITE
  payload copy from the SRB), and the slot becomes `DELIVERED`. If the output
  buffer is too small for 16 + packet length, returns `STATUS_BUFFER_TOO_SMALL`
  and leaves the slot `QUEUED`. A cancel/abort/reset flag recorded while the
  slot was `DELIVERING` completes the SRB with that status and returns an idle
  response (`Information = 0`) instead of a packet; a write-buffer mapping
  failure fails the SRB with HARDWARE ERROR / INTERNAL TARGET FAILURE.

**`COMPLETE_REQUEST`**:
- Packet must be 64..=1,048,640 bytes; the miniport validates ABI version, header
  size 64, `total_size == packet length`, nonzero `request_id`, known status
  (`<= HDX_STATUS_BUFFER_TOO_SMALL`), `payload_len == packet_len - 64`,
  `payload_len <= 1 MiB`, and zero reserved fields; otherwise
  `STATUS_INVALID_PARAMETER` and the pending SRB is untouched.
- Under the adapter lock the completion claims the matching slot **only if it
  is `DELIVERED` and `request_id` matches**. Completions for an idle queue, a
  `QUEUED` or `DELIVERING` slot, or a stale/older ID (for example after reset
  or abort) are acknowledged with a success envelope and touch no SRB.
- Semantic checks for the claimed SRB: on `SUCCESS`, READ must carry exactly the
  expected byte length, WRITE/FLUSH/UNMAP must carry zero payload, unknown
  opcodes fail; on non-success, payload must be zero. A mismatch fails the SRB
  with ABORTED COMMAND and returns `STATUS_INVALID_PARAMETER` from the IRP.
- On success: READ data is copied into the SRB buffer through
  `StorPortGetSystemAddress` after checking buffer size (failure yields HARDWARE
  ERROR/INTERNAL TARGET FAILURE); WRITE keeps its transfer length; FLUSH/UNMAP
  report zero transfer length. Completed/failed counters are updated and the SRB
  is completed with `StorPortNotification(RequestComplete, ...)`. The IRP
  completes with the 16-byte success envelope.
- Non-success statuses map to sense data: `OUT_OF_RANGE` -> ILLEGAL REQUEST /
  `0x21`; `NOT_CONNECTED` -> NOT READY / `0x3A`; `UNSUPPORTED` -> ILLEGAL
  REQUEST / `0x20`; `IO_ERROR` -> MEDIUM ERROR / `0x11`; `TIMEOUT` -> ABORTED
  COMMAND / `0x08`; `BUSY`/`CANCELLED` -> ABORTED COMMAND / `0x00`;
  `INVALID_REQUEST` -> ILLEGAL REQUEST / `0x24`; `INTERNAL` and others ->
  HARDWARE ERROR / `0x44`.

## 7. User-mode side

### 7.1 `driver_bridge.rs` (pure, tested)

Validates ABI request packets, applies geometry/read-only policy from the
configured backend, maps operations to the `RemoteBackend` trait
(`read_blocks`, `write_blocks`, `flush`, `unmap`) over a pinned `PinnedConnection`
HDP session, and builds a completion packet. Errors map to the ABI statuses
above (`NOT_CONNECTED`, `OUT_OF_RANGE`, `UNSUPPORTED`, `IO_ERROR`, `TIMEOUT`,
`INVALID_REQUEST`, `INTERNAL`, etc.). Pure logic is covered by service unit
tests with in-memory backends; no kernel device is needed.

### 7.2 `driver_ioctl.rs` (Windows only)

Locates the device with SetupAPI, opens the GLOBALROOT path, and sends the five
envelopes through `DeviceIoControl`. The service loop reuses one
`HDX_GET_REQUEST_BUFFER_SIZE` buffer for `GET_PENDING_REQUEST`, dispatches via
the pure executor, and answers with `COMPLETE_REQUEST`. It refreshes
`CONFIGURE_DEVICE` when the active remote session geometry changes and polls
`QUERY_DEVICE_STATE` at most every 250 ms while idle. Open/version results,
queue depth, in-flight/completed/failed counters, and the latest bridge error
(with a Unix-millisecond timestamp) are published to the runtime and returned
in `StatusReport.driver_bridge` / `driver_bridge_active`.

When the pure executor cannot use a packet (shorter than 16 bytes or request ID
0), the bridge logs it and keeps polling. Truncated packets that still expose a
nonzero request ID are converted by `driver_bridge.rs` into
`HDX_STATUS_INVALID_REQUEST` completions so the driver slot is released instead
of being left pending.

With **Gaming Mode** enabled and a phone connected, the idle loop requests a
cooperative `thread::sleep` of 1 ms instead of the normal 5 ms between polls;
there is no busy CPU core, and actual wake granularity depends on Windows timer
resolution. (The earlier 0.3.0-era service used a `thread::yield_now()` busy
loop; that was replaced on 2026-12-30.) Gaming Mode is persisted in the service
`config.json`, toggled through `SetGamingMode` (`set_gaming_mode`), and reported
in `StatusReport.gaming_mode`. It changes no network, GPU, encryption, or
anti-cheat behavior, and its latency/CPU benefit remains unmeasured.

Only `driver_ioctl.rs`, `main.rs`, and the scoped Windows ETW backend in
`present_monitor.rs` use `unsafe` in the service crate. The loop was originally
smoke-tested only against a **missing** device (logs Windows error 2 and retries
cleanly). Later-pass 2026-12-30: on the disposable VM the bridge opened real
driver 0.3.1, configured 2,621,440 blocks read-write, completed SCSI I/O and
UNMAP requests with `failed_requests=0`, and resumed after clean
reboot/reconnect (`TEST_RESULTS.md` sections 10.26-10.27). Driver Verifier and
mid-I/O cancel/disconnect/saturation stress remain unverified.

## 8. Driver package (INF / project)

- `HyperDriveVmd.inf`: `Class=SCSIAdapter`,
  `ClassGuid={4D36E97B-E325-11CE-BFC1-08002BE10318}`,
  `CatalogFile=HyperDriveVmd.cat`, `DriverVer=12/30/2026,0.3.1.0` (0.3.0.0 in
  the original package before the 2026-12-30 TRIM fix),
  `PnpLockdown=1`. Models: `NTamd64.10.0`, `NTamd64.10.0...16299`,
  `NTarm64.10.0...16299` -> `ROOT\HYPERDRIVEVMD`. CopyFiles to `13` (modern
  DriverStore `%13%\HyperDriveVmd.sys`) and `12` (legacy
  `%12%\HyperDriveVmd.sys`). Service name and binary are `HyperDriveVmd`,
  `ServiceType=1`, `StartType=3`, `ErrorControl=1`, `LoadOrderGroup=SCSI
  Miniport`, `PnpInterface "5"=1`.
- `HyperDriveVmd.vcxproj`: `WindowsTargetPlatformVersion` is intentionally left
  unset so the WDK resolves the latest installed SDK/WDK pair (setting the
  literal `10.0` breaks the WDK `MatchingWdkPresent` check),
  `WindowsKernelModeDriver10.0`, `ConfigurationType=Driver`, `DriverType=WDM`,
  `TargetVersion=Windows10`, `SignMode=Off`, `EnableInf2cat=true`,
  `Inf2CatUseLocalTime=true`, link output
  `..\artifacts\driver\$(Configuration)\$(Platform)\HyperDriveVmd.sys`, WDK
  `PackageDir` default
  `..\artifacts\driver\$(Configuration)\$(Platform)\HyperDriveVmd\` (staged
  `HyperDriveVmd.sys`, stamped `HyperDriveVmd.inf`, Inf2Cat-generated
  `HyperDriveVmd.cat`), intermediate `..\artifacts\obj\driver\...`, W4 +
  warnings as errors, no exceptions/RTTI, includes `virtual_disk` and
  `interfaces`, links `storport.lib`.
- Build: `driver\build-driver.ps1` (MSBuild + Inf2Cat for the selected
  configuration/platform, x64 default). It prefers Visual Studio's amd64
  `MSBuild.exe` (WDK 10.0.26100 no longer ships `x86\InfVerif.dll` for the
  32-bit MSBuild path), verifies the WDK `PackageDir` artifacts, and falls
  back to direct Inf2Cat with `/os:10_x64` or `/os:Server10_arm64`. See
  `driver\vm-test-plan.md`. A 2026-12-20 disposable VM run completed this
  unsigned x64 build cleanly (exit 0): `HyperDriveVmd.sys` 22528 bytes,
  `HyperDriveVmd.inf` 2413 bytes, `HyperDriveVmd.cat` 1322 bytes under
  `artifacts\driver\Release\x64\HyperDriveVmd\` (`TEST_RESULTS.md` section
  10.4). A later inspection pass on those unchanged artifacts (after pulling
  `a815276`, no rebuild) recorded an x64 native image importing only
  `storport.sys` and `ntoskrnl.exe`, with `Get-AuthenticodeSignature`
  `Status: NotSigned` for both `.sys` and `.cat` (`TEST_RESULTS.md` section
  10.5). On 2026-12-21 the catalog was test-signed and verified in the
  disposable Azure-hosted test VM with test signing enabled (certificate
  thumbprint `6757CFE95F9512E6A6348F3A19DA8F1EEC489F78`; `TEST_RESULTS.md`
  sections 10.9 and 10.10). Installation and runtime verification remained
  pending at that point; this is not Microsoft production signing.
  Later-pass 2026-12-30: 0.3.1 built cleanly with WDK `10.0.26100.0`, was
  test-signed only with thumbprint `76DF2EA267FA305341397C93C45F47F2EB91272D`,
  and loaded as `oem14.inf` after a clean reboot; real GPT/NTFS persistence,
  TRIM/UNMAP, post-trim I/O, `chkdsk`, and concurrent-copy hash checks passed
  (`TEST_RESULTS.md` sections 10.26-10.27). Production signing still does not
  exist, and old `oem12.inf` remains in the VM driver store.
- Install: `driver\install-driver.ps1` — `pnputil /add-driver <inf> /install`
  plus creating a root-enumerated `ROOT\HYPERDRIVEVMD` devnode
  (`SetupDiCreateDeviceInfo` + `DIF_REGISTERDEVICE`, invoked when the binding
  API reports `0xE000020B` / `ERROR_NO_SUCH_DEVINST`) and
  `newdev.dll!UpdateDriverForPlugAndPlayDevicesW` with
  `INSTALLFLAG_FORCE|INSTALLFLAG_NONINTERACTIVE` (`0x5`) to bind the package.
  Uninstall: `pnputil /remove-device` (fallback `Remove-PnpDevice`) and
  staged-package removal via `pnputil /enum-drivers` + `Win32_PnPSignedDriver`.
- Test signing: `driver\sign-driver-test.ps1` is for a **disposable VM only**.
  It creates a `CN=HyperDrive X Test Driver (DISPOSABLE VM)` code-signing
  certificate in `Cert:\LocalMachine\My`, exports the public `.cer` to
  `%ProgramData%\HyperDriveX-test-signing\HyperDriveXTestRoot.cer`, trusts it
  in LocalMachine Root + TrustedPublisher, signs the `.cat` with the newest SDK
  x64 `signtool.exe`, and verifies with `/pa /v`. It does **not** enable test
  signing or reboot; the VM test plan covers that. Production distribution
  requires a Microsoft-signed package (attestation/HLK), which does not exist.

## 9. Known driver limitations and open design items

- 64-slot FIFO queue only: no shared-memory ring, no per-CPU submission queues,
  no tagged queuing (`TaggedQueuing = FALSE`), and single-request delivery via
  one `GET_PENDING_REQUEST` at a time. The queue depth absorbs bursts; the
  bridge still drains one request per IOCTL round trip.
- 4 KiB logical sectors only; no 512-byte compatibility mode.
- No power-policy queue handling beyond completing flush/power SRBs.
- A completion rejected semantically fails the SRB with ABORTED COMMAND; the
  service logs the condition only if it observes the IRP failure.
- Gaming Mode now requests a cooperative 1 ms idle sleep instead of 5 ms while
  enabled, connected, and idle (replacing the earlier `yield_now()` busy loop);
  there is no busy CPU core, wake granularity depends on Windows timer
  resolution, and the latency/CPU tradeoff is unmeasured. It does not bypass,
  or promise to defeat, any Windows storage policy.
- No crash-dump or hibernation support is claimed.
- Hostile-input validation, timeout/cancel races, surprise removal, PnP power
  transitions, Driver Verifier, hard power-cut durability, and mid-I/O
  disconnect/saturation behavior remain unverified. Clean-reboot persistence,
  TRIM/UNMAP, post-trim I/O, `chkdsk`, and concurrent-copy hashes passed on the
  disposable test-signed 0.3.1 VM (`TEST_RESULTS.md` sections 10.26-10.27).
- Windows 10/11 accepted the tested `INQUIRY`/VPD (`0x00`, `0x80`, `0xB0`,
  `0xB2`)/`READ CAPACITY(10/16)`/`MODE SENSE` responses on the disposable VM and
  exposed GPT/NTFS/TRIM; broader Windows builds and storage traces remain
  unconfirmed.

## 10. Verification status of this host

Host: Windows, PowerShell 5.1, MSVC 14.44 / VS 2022 Build Tools MSBuild and
signtool exist; Windows Kits 10.0.22621.0 has **no kernel-mode WDK headers**;
no admin rights.

Performed:

- `driver/virtual_disk/driver.c`, `scsi.c`, `service.c` compiled with
  `cl.exe /nologo /c /W4 /WX /TC` against hand-written stub WDK headers in
  a temporary directory. This was a **C syntax/warning check only** — the stubs
  are not real WDK headers and nothing was built into a driver package.
- A host-side state-machine harness linked the same three `.c` files with
  stub Storport kernel primitives (temporary directory, not in the repository):
  **327 checks, 0 failures** covering DriverEntry flags
  (`MultipleRequestPerLu`), version 0.3.0 / config / state IOCTL framing,
  3-request FIFO delivery, delivery-time WRITE copy after source mutation,
  out-of-order completion, duplicate/unknown stale completions, malformed
  completion failure + sense mapping, 65th-request `BUSY`, reset of 64 queued
  SRBs, reset and abort during delivery (zero bytes returned, SRBs completed
  once), abort of delivered/queued SRBs, stale abort `ABORT_FAILED`,
  `STATUS_DEVICE_BUSY` on concurrent `GET_PENDING`, and small output buffer
  retention. This exercises C logic only; it is **not** a WDK build, not
  Storport, and not a VM test.
- `cargo test -p hyperdrive-windows-abi` passes 8 tests against the mirrored
  Rust ABI (version 0.3.0, `max_inflight = 64`, `HDX_CAP_MULTI_QUEUE`,
  unknown capability rejection).
- PowerShell scripts parse cleanly; non-admin/preflight runs exit 1 with a clear
  message.

Not performed (must be done in a disposable Windows 11 VM with VS 2022 + Windows
SDK + matching WDK): real build and link, Inf2Cat, signing, install, root device
creation, SCSI/IOCTL traffic, Disk Management, partition, NTFS format, I/O,
flush/unmap, timeout/abort/reset, surprise removal, power transitions, Driver
Verifier, HLK. The manual matrix is in `driver/vm-test-plan.md`; the control ABI
is specified above and in `interfaces/hyperdrive_ioctl.h`.

Later-pass note (2026-12-20): the disposable Windows 11 VM has now produced and
inspected an unsigned Release|x64 package (build evidence in `TEST_RESULTS.md`
section 10.4; `dumpbin` headers/imports and `NotSigned` Authenticode results in
section 10.5). That remains a package build/static-inspection result only; the
signing, install, root-device, SCSI/IOCTL, runtime, Driver Verifier, and HLK
items listed above are still not performed.

Further later-pass note (2026-12-21): the test signer ran successfully in the
disposable Azure-hosted test VM (certificate thumbprint
`6757CFE95F9512E6A6348F3A19DA8F1EEC489F78`; `signtool verify /pa /v`
succeeded; `TEST_RESULTS.md` section 10.10). This remains disposable-VM test
signing only; install, root-device, SCSI/IOCTL, runtime, Driver Verifier, and
HLK items are still not performed.

Another later-pass note (2026-12-21): the first test-signed install attempt
staged `HyperDriveVmd.inf` as `oem12.inf`, then failed with `0xE000020B`
(`ERROR_NO_SUCH_DEVINST`) because the installer had not created the
root-enumerated devnode before calling `UpdateDriverForPlugAndPlayDevicesW`.
The installer was fixed to create the devnode and retry binding, but the fix
has not yet been exercised on the VM (`TEST_RESULTS.md` section 10.11). Install,
root-device, SCSI/IOCTL, runtime, Driver Verifier, and HLK items remain
unperformed.

Another later-pass note (2026-12-21): the first rerun of that fix created a
root-enumerated instance using the class name `SCSIAdapter` as `DeviceName`
rather than root device ID `HYPERDRIVEVMD`, so binding matched the hardware ID
but no `ROOT\HYPERDRIVEVMD\0000` instance was present during verification
(`TEST_RESULTS.md` section 10.12). The installer now passes `HYPERDRIVEVMD` and
removes mis-enumerated instances matching `ROOT\HYPERDRIVEVMD` before binding;
the VM rerun is pending. Install, root-device, SCSI/IOCTL, runtime, Driver
Verifier, and HLK items remain unperformed.

Another later-pass note (2026-12-21): the next rerun failed before cleanup
because the same PowerShell session still held the older inline
`HyperDriveDeviceApi` type, which lacked `FindPresentInstancesByHardwareId`.
`pnputil /enum-devices /class SCSIAdapter` confirmed the misnamed node
`ROOT\SCSIADAPTER\0000` (`HyperDrive X Virtual Disk Adapter`, `Status:
Started`, `Driver Name: oem12.inf`) and no `ROOT\HYPERDRIVEVMD*` device existed
(`TEST_RESULTS.md` section 10.13). The helper class is now
`HyperDriveDeviceApiV2` so a newly pulled script compiles fresh even in an old
session; the VM rerun is pending. Install, root-device, SCSI/IOCTL, runtime,
Driver Verifier, and HLK items remain unperformed.

Another later-pass note (2026-12-21): after pulling `3cbff38`, the installer
removed misnamed `ROOT\SCSIADAPTER\0000`, created `ROOT\HYPERDRIVEVMD\0000`,
bound the test-signed `oem12.inf` package, and verification reported
`status=OK class=SCSIAdapter name=HyperDrive X Virtual Disk Adapter`;
`Get-PnpDevice` showed `Status: OK`, `Problem: CM_PROB_NONE`, and `pnputil
/enum-devices /class SCSIAdapter` showed `Status: Started`, `Driver Name:
oem12.inf` (`TEST_RESULTS.md` section 10.14). This is disposable-VM test-only
signing, not production signing. Service install/bridge, SCSI/IOCTL runtime,
Driver Verifier, and HLK items remain unperformed.

Third later-pass note (2026-12-21): `installer\install-service.ps1
-DriverBridge` registered `HyperDriveXService` as LocalSystem auto-start on
the VM, but first start failed (`1066`/`1`, event `7024`) before runtime init
because `Options::parse` rejected the SCM-supplied service-name `argv[0]`. The
parser fix and startup diagnostics are local-only pending VM re-verification;
service start, driver-open IOCTL bridge, SCSI runtime, Driver Verifier, and HLK
remain unperformed (`TEST_RESULTS.md` section 10.15).

Fourth later-pass note (2026-12-21): after pulling `b9d8b84` and rebuilding on
the disposable VM, `installer\install-service.ps1 -DriverBridge` left
`HyperDriveXService` `Running`/`Automatic` as LocalSystem; `service.log`
records runtime init, control API `127.0.0.1:47610`, `driver bridge loop
starting`, and `opened driver ROOT\HYPERDRIVEVMD (ABI v1, driver 0.3.0, max
256 blocks, 64 in flight, capabilities 0xF)`. This is the first real driver
open + `GET_VERSION` exchange through the service bridge, under disposable-VM
test-only signing (`TEST_RESULTS.md` section 10.16).

Fifth later-pass note (2026-12-21): control-API `status` on the same VM
returned `driver_bridge_active: true`, driver 0.3.0, ABI 1, max_inflight/queue
depth 64, and no `last_error`; after `Restart-Service HyperDriveXService` the
DPAPI identity/fingerprint stayed unchanged, no new identity was generated,
`service-error.log` was absent, and the bridge reopened
`ROOT\HYPERDRIVEVMD`/`GET_VERSION` (`TEST_RESULTS.md` section 10.17). Captured
ACLs showed service-created `control.token`/`identity.dpapi` inherited
`Users:(I)(RX)`; the installer now re-applies explicit post-start ACLs locally
(pending VM re-verification). Steady-state `GET_PENDING_REQUEST`/
`QUERY_DEVICE_STATE` polling, `CONFIGURE_DEVICE`, SCSI/disk appearance,
I/O/flush/UNMAP, Driver Verifier, HLK, and reinstall remain unperformed.

Sixth later-pass note (2026-12-21): after rerunning the installer on the VM,
`HyperDriveXService` stayed `Running`/`Automatic` and `icacls` confirmed
explicit post-start ACLs: `control.token` = Administrators/SYSTEM `(F)` +
Users `(R)`; `identity.dpapi` = Administrators/SYSTEM `(F)` only, both without
inherited ACEs (`vault.key.dpapi` absent, so its branch is unverified;
`TEST_RESULTS.md` section 10.18). Steady-state `GET_PENDING_REQUEST`/
`QUERY_DEVICE_STATE` polling, `CONFIGURE_DEVICE`, SCSI/disk appearance,
I/O/flush/UNMAP, Driver Verifier, HLK, and reinstall remained unperformed at
that point.

Seventh later-pass note (2026-12-30, disposable VM only): real-stack testing
with 0.3.0 found TRIM failed (`StorageWMI 43022`) because VPD page `0xB2` and
`READ CAPACITY(16)` LBPME/LBPRZ were missing. Commit `10749dd` fixed both and
bumped the driver/ABI/INF to 0.3.1; local targeted tests passed
(`hyperdrive-windows-abi` 8/8; `hyperdrive-service --test runtime` 12/12). The
WDK `10.0.26100.0` Release|x64 build was clean with zero warnings/errors;
test-signed only (certificate thumbprint
`76DF2EA267FA305341397C93C45F47F2EB91272D`). Hashes: `HyperDriveVmd.sys`
23,040 bytes / `1F514178B39D5AFFCC9A3A81D213780C7434B238DF221AAFDCE1E2B945853E51`;
INF `562D060ECBA1B7E86A0B4AC654108365DB49FDF9186D7EDD42C6192253BDD506`;
signed catalog `A184931FFE86153F699A5D1BC1F0917F88909BFA08027BC5C481ECEF9E70FE6A`.
`pnputil /add-driver /install` timed out (`481`) and needed a clean reboot;
afterwards PnP loaded 0.3.1.0 via `oem14.inf` (`ROOT\HYPERDRIVEVMD\0000`,
`Status=OK`, `ProblemCode=0`), while old `oem12.inf` remained staged. The
service opened driver 0.3.1, configured 2,621,440 blocks, and served a 10 GiB
GPT disk with NTFS `E:` (`HDXTest`); the pre-existing 8 MiB file/SHA-256
survived the clean reboot/driver replacement. `Optimize-Volume -ReTrim`
completed 100% (`Allocations trimmed = 8`, `7.96 GB`), bridge completed
requests rose `89 -> 1190` with `failed_requests=0`, backend allocation fell
`17968 -> 9777` blocks after reconnect, post-trim 4 MiB write/flush/read hash
matched, `chkdsk E: /scan` was clean, and 16 concurrent `robocopy /MT:8` files
matched hashes (`TEST_RESULTS.md` sections 10.26-10.27). Still unverified/open:
Driver Verifier, hard power-cut durability (clean reboot only), mid-I/O
disconnect/timeout/cancel/queue-saturation, driver uninstall/reinstall cleanup,
production signing/attestation/HLK, real phone/APK/Keystore custody,
throughput benchmarks, and independent review.
