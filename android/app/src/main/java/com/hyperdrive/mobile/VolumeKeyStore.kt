package com.hyperdrive.mobile

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import java.security.KeyStore
import java.security.SecureRandom
import java.util.Base64
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * Wraps the random 256-bit format-v2 store volume key with an Android
 * Keystore AES-256-GCM wrapping key. Only the raw 32-byte key is returned to
 * the caller, which must zero it after the native open call completes.
 */
object VolumeKeyStore {
    private const val PREFS_NAME = "hyperdrive_secrets"
    private const val KEY_WRAPPED_VOLUME_KEY = "wrapped_volume_key"
    private const val KEYSTORE_PROVIDER = "AndroidKeyStore"
    private const val KEY_ALIAS = "hyperdrive_volume_wrapping_key"
    private const val TRANSFORMATION = "AES/GCM/NoPadding"
    private const val BLOB_VERSION: Byte = 1
    private const val IV_LENGTH = 12
    private const val KEY_LENGTH = 32
    private const val GCM_TAG_BITS = 128
    private const val GCM_TAG_BYTES = GCM_TAG_BITS / 8
    private const val BLOB_LENGTH = 2 + IV_LENGTH + KEY_LENGTH + GCM_TAG_BYTES
    private val AAD = "HDX-VOLUME-KEY-V1".toByteArray(Charsets.UTF_8)

    @Synchronized
    fun hasWrappedKey(context: Context): Boolean {
        val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        return prefs.getString(KEY_WRAPPED_VOLUME_KEY, null) != null
    }

    @Synchronized
    fun load(context: Context): ByteArray {
        val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        val stored = prefs.getString(KEY_WRAPPED_VOLUME_KEY, null)
            ?: throw IllegalStateException("No wrapped volume key is stored")
        return decrypt(stored)
    }

    @Synchronized
    fun create(context: Context): ByteArray {
        val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        if (prefs.getString(KEY_WRAPPED_VOLUME_KEY, null) != null) {
            throw IllegalStateException("A wrapped volume key already exists")
        }
        val key = ByteArray(KEY_LENGTH)
        try {
            val random = SecureRandom()
            do {
                random.nextBytes(key)
            } while (key.all { it.toInt() == 0 })
            val wrapped = encrypt(key)
            if (!prefs.edit().putString(KEY_WRAPPED_VOLUME_KEY, wrapped).commit()) {
                throw IllegalStateException("Could not persist wrapped volume key")
            }
            return key
        } catch (error: Throwable) {
            key.fill(0)
            throw error
        }
    }

    @Synchronized
    fun clear(context: Context) {
        val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        if (!prefs.edit().remove(KEY_WRAPPED_VOLUME_KEY).commit()) {
            throw IllegalStateException("Could not clear wrapped volume key")
        }
    }

    private fun wrappingKey(): SecretKey {
        val keyStore = KeyStore.getInstance(KEYSTORE_PROVIDER).apply { load(null) }
        val existing = keyStore.getKey(KEY_ALIAS, null) as? SecretKey
        if (existing != null) {
            return existing
        }
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE_PROVIDER)
        generator.init(
            KeyGenParameterSpec.Builder(
                KEY_ALIAS,
                KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
            )
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .setRandomizedEncryptionRequired(true)
                .build(),
        )
        return generator.generateKey()
    }

    private fun encrypt(plaintext: ByteArray): String {
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, wrappingKey())
        cipher.updateAAD(AAD)
        val iv = cipher.iv
        if (iv.size != IV_LENGTH) {
            throw IllegalStateException("Unexpected GCM IV length")
        }
        val ciphertext = cipher.doFinal(plaintext)
        if (ciphertext.size != KEY_LENGTH + GCM_TAG_BYTES) {
            throw IllegalStateException("Unexpected wrapped volume key length")
        }
        val blob = ByteArray(BLOB_LENGTH)
        blob[0] = BLOB_VERSION
        blob[1] = IV_LENGTH.toByte()
        System.arraycopy(iv, 0, blob, 2, IV_LENGTH)
        System.arraycopy(ciphertext, 0, blob, 2 + IV_LENGTH, ciphertext.size)
        return Base64.getEncoder().encodeToString(blob)
    }

    private fun decrypt(encoded: String): ByteArray {
        val blob = try {
            Base64.getDecoder().decode(encoded)
        } catch (error: IllegalArgumentException) {
            throw IllegalStateException("Stored volume key is not valid base64", error)
        }
        if (blob.size < 2 || blob[0] != BLOB_VERSION) {
            throw IllegalStateException("Unsupported stored volume key format")
        }
        val ivLength = blob[1].toInt() and 0xFF
        if (ivLength != IV_LENGTH || blob.size != BLOB_LENGTH) {
            throw IllegalStateException("Stored volume key is malformed")
        }
        val iv = blob.copyOfRange(2, 2 + IV_LENGTH)
        val ciphertext = blob.copyOfRange(2 + IV_LENGTH, BLOB_LENGTH)
        val plaintext = try {
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(
                Cipher.DECRYPT_MODE,
                wrappingKey(),
                GCMParameterSpec(GCM_TAG_BITS, iv),
            )
            cipher.updateAAD(AAD)
            cipher.doFinal(ciphertext)
        } catch (error: Throwable) {
            throw IllegalStateException("Could not decrypt stored volume key", error)
        }
        if (plaintext.size != KEY_LENGTH) {
            plaintext.fill(0)
            throw IllegalStateException("Stored volume key has an invalid length")
        }
        return plaintext
    }
}
