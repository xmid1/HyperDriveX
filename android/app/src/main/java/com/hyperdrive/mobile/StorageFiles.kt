package com.hyperdrive.mobile

import android.content.Context
import java.io.File
import java.security.SecureRandom
import java.util.Base64

data class PairingOfferState(
    val code: String,
    val advertisedHost: String,
    val expiresAtMs: Long,
)

data class HostSnapshot(
    val active: Boolean = false,
    val state: String = "",
    val committedSequence: Long = 0,
    val pendingRequests: Long = 0,
    val capacityBlocks: Long = 0,
    val allocatedBlocks: Long = 0,
    val recoveryTransactions: Long = 0,
    val recoveryTailDiscarded: Boolean = false,
    val storeGeneration: Long = 0,
    val journalBytesUsed: Long = 0,
    val readOnly: Boolean = false,
    val allowTrim: Boolean = false,
    val encrypted: Boolean = false,
    val keyEpoch: Long = 0,
    val storeFormatVersion: Long = 0,
    val storeFile: String = "",
    val storeExists: Boolean = false,
    val lastError: String? = null,
    val transportRunning: Boolean = false,
    val transportPort: Int = 0,
    val transportAuthRequired: Boolean = true,
    val pairingActive: Boolean = false,
    val pairedClients: Int = 0,
    val activeSessions: Int = 0,
    val totalConnections: Long = 0,
    val totalSessions: Long = 0,
    val totalPairings: Long = 0,
    val failedConnections: Long = 0,
    val transportError: String? = null,
    val pairingOffer: PairingOfferState? = null,
    val pairedFingerprints: List<String> = emptyList(),
)

object StorageFiles {
    private const val PREFS_NAME = "hyperdrive"
    private const val KEY_DISK_UUID = "disk_uuid"
    private const val STORE_FILE = "hyperdrive.hdx"

    fun directory(context: Context): File {
        val external = context.getExternalFilesDir(null)
        val directory = File(external ?: context.filesDir, "storage")
        if (!directory.exists()) {
            directory.mkdirs()
        }
        return directory
    }

    fun storeFile(context: Context): File = File(directory(context), STORE_FILE)

    private fun randomDiskUuid(): ByteArray {
        val random = SecureRandom()
        val uuid = ByteArray(16)
        do {
            random.nextBytes(uuid)
        } while (uuid.all { it.toInt() == 0 })
        return uuid
    }

    private fun persistDiskUuid(context: Context, uuid: ByteArray) {
        val encoded = Base64.getEncoder().encodeToString(uuid)
        val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        if (!prefs.edit().putString(KEY_DISK_UUID, encoded).commit()) {
            throw IllegalStateException("Could not persist disk UUID")
        }
    }

    fun diskUuid(context: Context): ByteArray {
        val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        val stored = prefs.getString(KEY_DISK_UUID, null)
        if (stored != null) {
            val decoded = runCatching { Base64.getDecoder().decode(stored) }.getOrNull()
            if (decoded != null && decoded.size == 16 && decoded.any { it.toInt() != 0 }) {
                return decoded
            }
        }
        return rotateDiskUuid(context)
    }

    fun rotateDiskUuid(context: Context): ByteArray {
        val uuid = randomDiskUuid()
        persistDiskUuid(context, uuid)
        return uuid
    }

    fun randomNonce(): ByteArray = ByteArray(16).also { SecureRandom().nextBytes(it) }

    fun randomSessionId(): Long {
        val random = SecureRandom()
        while (true) {
            val value = random.nextLong() and Long.MAX_VALUE
            if (value != 0L) {
                return value
            }
        }
    }
}

object PairingStore {
    private const val PREFS_NAME = "hyperdrive_pairing"
    private const val KEY_PAIRED = "paired_fingerprints"
    private const val FINGERPRINT_BYTES = 32

    fun load(context: Context): ByteArray {
        val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        val encoded = prefs.getString(KEY_PAIRED, null) ?: return ByteArray(0)
        val bytes = runCatching { Base64.getDecoder().decode(encoded) }.getOrNull()
            ?: return ByteArray(0)
        if (bytes.isEmpty() || bytes.size % FINGERPRINT_BYTES != 0) {
            return ByteArray(0)
        }
        var offset = 0
        while (offset < bytes.size) {
            if ((offset until offset + FINGERPRINT_BYTES).all { bytes[it].toInt() == 0 }) {
                return ByteArray(0)
            }
            offset += FINGERPRINT_BYTES
        }
        return bytes
    }

    fun save(context: Context, bytes: ByteArray) {
        require(bytes.size % FINGERPRINT_BYTES == 0) { "Fingerprint bytes must be 32-byte records" }
        val encoded = Base64.getEncoder().encodeToString(bytes)
        val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        if (!prefs.edit().putString(KEY_PAIRED, encoded).commit()) {
            throw IllegalStateException("Could not persist paired computers")
        }
    }

    fun clear(context: Context) {
        val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        if (!prefs.edit().remove(KEY_PAIRED).commit()) {
            throw IllegalStateException("Could not clear paired computers")
        }
    }

    fun formatFingerprints(bytes: ByteArray): List<String> {
        if (bytes.isEmpty() || bytes.size % FINGERPRINT_BYTES != 0) {
            return emptyList()
        }
        return (0 until bytes.size step FINGERPRINT_BYTES).map { offset ->
            (0 until FINGERPRINT_BYTES step 2).joinToString(":") { index ->
                val first = bytes[offset + index].toInt() and 0xFF
                val second = bytes[offset + index + 1].toInt() and 0xFF
                "%02X%02X".format(first, second)
            }
        }
    }
}
