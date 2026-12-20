package com.hyperdrive.mobile

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.graphics.drawable.Icon
import android.os.Binder
import android.os.Build
import android.os.IBinder
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledExecutorService
import java.util.concurrent.TimeUnit

class HyperDriveService : Service() {
    private val lock = Any()
    private var handle = 0L
    private var transportHandle = 0L
    private var lastError: String? = null
    private var transportError: String? = null
    private var pairingOffer: PairingOfferState? = null
    private var pairedFingerprints = ByteArray(0)
    private var syncExecutor: ScheduledExecutorService? = null
    private val binder = LocalBinder()

    inner class LocalBinder : Binder() {
        fun refresh(): HostSnapshot = this@HyperDriveService.refresh()

        fun stopSharing() = this@HyperDriveService.stopSharing()

        fun eraseStore(): Boolean = this@HyperDriveService.eraseStore()

        fun createPairingOffer(advertisedHost: String): PairingOfferState? =
            this@HyperDriveService.createPairingOffer(advertisedHost)

        fun cancelPairingOffer() = this@HyperDriveService.cancelPairingOffer()

        fun forgetPairedClients(): Boolean = this@HyperDriveService.forgetPairedClients()
    }

    override fun onCreate() {
        super.onCreate()
        createNotificationChannel()
    }

    override fun onBind(intent: Intent?): IBinder = binder

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP -> {
                stopSharing()
                return START_NOT_STICKY
            }
            ACTION_START -> {
                startFollowingNotification(buildNotification("Opening local storage..."))
                val capacityBlocks = intent.getLongExtra(EXTRA_CAPACITY_BLOCKS, DEFAULT_CAPACITY_BLOCKS)
                val journalBytes = intent.getLongExtra(EXTRA_JOURNAL_BYTES, DEFAULT_JOURNAL_BYTES)
                val checkpointBytes = intent.getLongExtra(EXTRA_CHECKPOINT_BYTES, DEFAULT_CHECKPOINT_BYTES)
                val readOnly = intent.getBooleanExtra(EXTRA_READ_ONLY, false)
                val allowTrim = intent.getBooleanExtra(EXTRA_ALLOW_TRIM, true)
                openHost(capacityBlocks, journalBytes, checkpointBytes, readOnly, allowTrim)
            }
        }
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        synchronized(lock) {
            closeHostLocked()
            lastError = null
            transportError = null
        }
        super.onDestroy()
    }

    private fun openHost(
        capacityBlocks: Long,
        journalBytes: Long,
        checkpointBytes: Long,
        readOnly: Boolean,
        allowTrim: Boolean,
    ) {
        synchronized(lock) {
            closeHostLocked()
            lastError = null
            var volumeKey: ByteArray? = null
            try {
                val file = StorageFiles.storeFile(this)
                val create = !file.exists()
                val diskUuid = StorageFiles.diskUuid(this)
                val serverNonce = StorageFiles.randomNonce()
                val sessionId = StorageFiles.randomSessionId()
                val effectiveAllowTrim = allowTrim && !readOnly
                volumeKey = when {
                    VolumeKeyStore.hasWrappedKey(this) -> VolumeKeyStore.load(this)
                    create -> VolumeKeyStore.create(this)
                    else -> null
                }
                val key = volumeKey
                val opened = if (key != null) {
                    NativeBridge.nativeOpenServerEncrypted(
                        file.absolutePath,
                        create,
                        capacityBlocks,
                        journalBytes,
                        checkpointBytes,
                        diskUuid,
                        serverNonce,
                        sessionId,
                        "HyperDrive Mobile",
                        MAX_REQUEST_BLOCKS,
                        readOnly,
                        effectiveAllowTrim,
                        key,
                    )
                } else {
                    NativeBridge.nativeOpenServer(
                        file.absolutePath,
                        create,
                        capacityBlocks,
                        journalBytes,
                        checkpointBytes,
                        diskUuid,
                        serverNonce,
                        sessionId,
                        "HyperDrive Mobile",
                        MAX_REQUEST_BLOCKS,
                        readOnly,
                        effectiveAllowTrim,
                    )
                }
                if (opened == 0L) {
                    lastError = "Native host returned an invalid handle"
                } else {
                    handle = opened
                    startTransportLocked()
                }
            } catch (error: Throwable) {
                lastError = error.message ?: error.javaClass.simpleName
                handle = 0L
            } finally {
                volumeKey?.fill(0)
            }
            updateNotificationLocked()
        }
    }

    private fun startTransportLocked(): Boolean {
        stopTransportLocked()
        if (handle == 0L) {
            return false
        }
        var identity: ByteArray? = null
        return try {
            identity = IdentityStore.loadOrCreate(this)
            val paired = PairingStore.load(this)
            val started = NativeBridge.nativeStartTransport(
                handle,
                identity,
                0,
                true,
                paired,
            )
            if (started == 0L) {
                transportError = "Native transport returned an invalid handle"
                false
            } else {
                transportHandle = started
                pairedFingerprints = paired
                transportError = null
                startPairingSyncLocked()
                true
            }
        } catch (error: Throwable) {
            transportError = error.message ?: error.javaClass.simpleName
            transportHandle = 0L
            false
        } finally {
            identity?.fill(0)
        }
    }

    private fun stopTransportLocked() {
        stopPairingSyncLocked()
        val active = transportHandle
        transportHandle = 0L
        pairingOffer = null
        if (active != 0L) {
            try {
                NativeBridge.nativeStopTransport(active)
            } catch (_: Throwable) {
            }
        }
    }

    private fun startPairingSyncLocked() {
        stopPairingSyncLocked()
        val executor = Executors.newSingleThreadScheduledExecutor { runnable ->
            Thread(runnable, "hyperdrive-pairing-sync").apply { isDaemon = true }
        }
        syncExecutor = executor
        executor.scheduleAtFixedRate({
            synchronized(lock) {
                if (transportHandle != 0L) {
                    syncPairedClientsLocked()
                    refreshPairingOfferLocked()
                }
            }
        }, 0L, 400L, TimeUnit.MILLISECONDS)
    }

    private fun stopPairingSyncLocked() {
        syncExecutor?.shutdownNow()
        syncExecutor = null
    }

    private fun syncPairedClientsLocked() {
        val active = transportHandle
        if (active == 0L) {
            return
        }
        try {
            val current = NativeBridge.nativePairedFingerprints(active)
            if (!current.contentEquals(pairedFingerprints)) {
                PairingStore.save(this, current)
                pairedFingerprints = current
            }
        } catch (error: Throwable) {
            transportError = error.message ?: error.javaClass.simpleName
        }
    }

    private fun refreshPairingOfferLocked() {
        val offer = pairingOffer ?: return
        val active = transportHandle
        if (active == 0L) {
            pairingOffer = null
            return
        }
        val now = System.currentTimeMillis()
        val stillActive = runCatching {
            NativeBridge.nativeTransportPairingActive(active)
        }.getOrDefault(false)
        if (now > offer.expiresAtMs || !stillActive) {
            pairingOffer = null
            if (stillActive) {
                try {
                    NativeBridge.nativeCancelPairingOffer(active)
                } catch (_: Throwable) {
                    // The offer is already gone on the native side.
                }
            }
        }
    }

    private fun createPairingOffer(advertisedHost: String): PairingOfferState? = synchronized(lock) {
        val active = transportHandle
        if (active == 0L) {
            transportError = if (handle == 0L) {
                "Start the local host before pairing"
            } else {
                "TLS transport is not running"
            }
            return null
        }
        val host = advertisedHost.trim()
        if (host.isEmpty()) {
            transportError = "Enter the phone's reachable address"
            return null
        }
        try {
            val now = System.currentTimeMillis()
            val code = NativeBridge.nativeCreatePairingOffer(active, host, now)
            val offer = PairingOfferState(
                code = code,
                advertisedHost = host,
                expiresAtMs = now + PAIRING_OFFER_TTL_MS,
            )
            pairingOffer = offer
            transportError = null
            offer
        } catch (error: Throwable) {
            transportError = error.message ?: error.javaClass.simpleName
            null
        }
    }

    private fun cancelPairingOffer() = synchronized(lock) {
        pairingOffer = null
        val active = transportHandle
        if (active != 0L) {
            try {
                NativeBridge.nativeCancelPairingOffer(active)
            } catch (error: Throwable) {
                transportError = error.message ?: error.javaClass.simpleName
            }
        }
    }

    private fun forgetPairedClients(): Boolean = synchronized(lock) {
        try {
            PairingStore.clear(this)
        } catch (error: Throwable) {
            transportError = error.message ?: error.javaClass.simpleName
            return false
        }
        pairedFingerprints = ByteArray(0)
        pairingOffer = null
        if (transportHandle != 0L) {
            startTransportLocked()
        } else {
            transportError = null
            true
        }
    }

    private fun stopSharing() {
        synchronized(lock) {
            closeHostLocked()
            lastError = null
            transportError = null
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.N) {
            stopForeground(STOP_FOREGROUND_REMOVE)
        }
        stopSelf()
    }

    private fun closeHostLocked() {
        stopTransportLocked()
        if (handle != 0L) {
            try {
                NativeBridge.nativeCloseServer(handle)
            } catch (_: Throwable) {
            }
            handle = 0L
        }
        transportError = null
        pairedFingerprints = ByteArray(0)
    }

    private fun eraseStore(): Boolean = synchronized(lock) {
        if (handle != 0L) {
            lastError = "Stop the host before erasing the store"
            return false
        }
        val file = StorageFiles.storeFile(this)
        if (file.exists() && !file.delete()) {
            lastError = "Could not erase ${file.name}"
            return false
        }
        try {
            VolumeKeyStore.clear(this)
            StorageFiles.rotateDiskUuid(this)
            lastError = null
            true
        } catch (error: Throwable) {
            lastError = error.message ?: error.javaClass.simpleName
            false
        }
    }

    fun refresh(): HostSnapshot = synchronized(lock) {
        snapshotLocked()
    }

    private fun snapshotLocked(): HostSnapshot {
        val activeHandle = handle
        val storeFile = StorageFiles.storeFile(this)
        if (activeHandle == 0L) {
            return HostSnapshot(
                active = false,
                storeFile = storeFile.name,
                storeExists = storeFile.exists(),
                lastError = lastError,
                transportError = transportError,
            )
        }
        val activeTransport = transportHandle
        if (activeTransport != 0L) {
            syncPairedClientsLocked()
            refreshPairingOfferLocked()
        }
        return try {
            var snapshot = HostSnapshot(
                active = true,
                state = NativeBridge.nativeState(activeHandle),
                committedSequence = NativeBridge.nativeCommittedSequence(activeHandle),
                pendingRequests = NativeBridge.nativePendingRequests(activeHandle),
                capacityBlocks = NativeBridge.nativeCapacityBlocks(activeHandle),
                allocatedBlocks = NativeBridge.nativeAllocatedBlocks(activeHandle),
                recoveryTransactions = NativeBridge.nativeRecoveryTransactions(activeHandle),
                recoveryTailDiscarded = NativeBridge.nativeRecoveryTailDiscarded(activeHandle),
                storeGeneration = NativeBridge.nativeStoreGeneration(activeHandle),
                journalBytesUsed = NativeBridge.nativeJournalBytesUsed(activeHandle),
                readOnly = NativeBridge.nativeReadOnly(activeHandle),
                allowTrim = NativeBridge.nativeAllowTrim(activeHandle),
                encrypted = NativeBridge.nativeEncrypted(activeHandle),
                keyEpoch = NativeBridge.nativeKeyEpoch(activeHandle),
                storeFormatVersion = NativeBridge.nativeStoreFormatVersion(activeHandle),
                storeFile = storeFile.name,
                storeExists = true,
                lastError = lastError,
                transportError = transportError,
            )
            if (activeTransport != 0L) {
                try {
                    val nativeError = NativeBridge.nativeTransportLastError(activeTransport)
                        .ifBlank { null }
                    snapshot = snapshot.copy(
                        transportRunning = NativeBridge.nativeTransportRunning(activeTransport),
                        transportPort = NativeBridge.nativeTransportPort(activeTransport),
                        transportAuthRequired = NativeBridge.nativeTransportAuthRequired(activeTransport),
                        pairingActive = NativeBridge.nativeTransportPairingActive(activeTransport),
                        pairedClients = NativeBridge.nativeTransportPairedCount(activeTransport),
                        activeSessions = NativeBridge.nativeTransportActiveSessions(activeTransport),
                        totalConnections = NativeBridge.nativeTransportTotalConnections(activeTransport),
                        totalSessions = NativeBridge.nativeTransportTotalSessions(activeTransport),
                        totalPairings = NativeBridge.nativeTransportTotalPairings(activeTransport),
                        failedConnections = NativeBridge.nativeTransportFailedConnections(activeTransport),
                        transportError = transportError ?: nativeError,
                        pairingOffer = pairingOffer,
                        pairedFingerprints = PairingStore.formatFingerprints(pairedFingerprints),
                    )
                } catch (error: Throwable) {
                    transportError = error.message ?: error.javaClass.simpleName
                    snapshot = snapshot.copy(transportError = transportError)
                }
            }
            snapshot
        } catch (error: Throwable) {
            val message = error.message ?: error.javaClass.simpleName
            lastError = message
            closeHostLocked()
            HostSnapshot(
                active = false,
                storeFile = storeFile.name,
                storeExists = storeFile.exists(),
                lastError = message,
                transportError = transportError,
            )
        }
    }

    private fun updateNotificationLocked() {
        val snapshot = snapshotLocked()
        val text = when {
            snapshot.lastError != null -> "Storage error: ${snapshot.lastError}"
            snapshot.transportError != null -> "Transport error: ${snapshot.transportError}"
            snapshot.active && snapshot.transportRunning ->
                "Sharing on port ${snapshot.transportPort} · ${snapshot.pairedClients} paired"
            snapshot.active -> "Local store active; TLS transport unavailable"
            else -> "Stopped"
        }
        val notification = buildNotification(text)
        val manager = getSystemService(NotificationManager::class.java)
        manager.notify(NOTIFICATION_ID, notification)
    }

    private fun startFollowingNotification(notification: Notification) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(
                NOTIFICATION_ID,
                notification,
                ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE,
            )
        } else {
            startForeground(NOTIFICATION_ID, notification)
        }
    }

    private fun createNotificationChannel() {
        val channel = NotificationChannel(
            CHANNEL_ID,
            "Storage sharing",
            NotificationManager.IMPORTANCE_LOW,
        ).apply {
            description = "Shown while the local HyperDrive storage host is running."
            setShowBadge(false)
        }
        getSystemService(NotificationManager::class.java).createNotificationChannel(channel)
    }

    private fun buildNotification(text: String): Notification {
        val openIntent = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val stopIntent = PendingIntent.getService(
            this,
            1,
            Intent(this, HyperDriveService::class.java).setAction(ACTION_STOP),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val stopAction = Notification.Action.Builder(
            Icon.createWithResource(this, R.drawable.ic_stop),
            "Stop sharing",
            stopIntent,
        ).build()
        return Notification.Builder(this, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle("HyperDrive Mobile")
            .setContentText(text)
            .setContentIntent(openIntent)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .addAction(stopAction)
            .build()
    }

    companion object {
        const val ACTION_START = "com.hyperdrive.mobile.action.START"
        const val ACTION_STOP = "com.hyperdrive.mobile.action.STOP"
        const val EXTRA_CAPACITY_BLOCKS = "capacity_blocks"
        const val EXTRA_JOURNAL_BYTES = "journal_bytes"
        const val EXTRA_CHECKPOINT_BYTES = "checkpoint_bytes"
        const val EXTRA_READ_ONLY = "read_only"
        const val EXTRA_ALLOW_TRIM = "allow_trim"
        const val DEFAULT_CAPACITY_BLOCKS = 10L * 1024 * 1024 * 1024 / 4096
        const val DEFAULT_JOURNAL_BYTES = 4L * 1024 * 1024
        const val DEFAULT_CHECKPOINT_BYTES = 4L * 1024 * 1024
        private const val MAX_REQUEST_BLOCKS = 256
        private const val CHANNEL_ID = "hyperdrive_storage"
        private const val NOTIFICATION_ID = 1001
        private const val PAIRING_OFFER_TTL_MS = 120_000L
    }
}
