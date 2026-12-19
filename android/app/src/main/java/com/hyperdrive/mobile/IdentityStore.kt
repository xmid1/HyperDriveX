package com.hyperdrive.mobile

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import java.security.KeyStore
import java.util.Base64
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * Persists the native device identity bundle encrypted with an Android
 * Keystore AES-256-GCM wrapping key. The wrapping key is non-exportable; the
 * identity bundle itself is returned to native only while starting transport.
 */
object IdentityStore {
    private const val PREFS_NAME = "hyperdrive_secrets"
    private const val KEY_WRAPPED_IDENTITY = "wrapped_identity"
    private const val KEYSTORE_PROVIDER = "AndroidKeyStore"
    private const val KEY_ALIAS = "hyperdrive_identity_wrapping_key"
    private const val TRANSFORMATION = "AES/GCM/NoPadding"
    private const val BLOB_VERSION: Byte = 1
    private const val GCM_TAG_BITS = 128

    @Synchronized
    fun loadOrCreate(context: Context): ByteArray {
        val prefs = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        val stored = prefs.getString(KEY_WRAPPED_IDENTITY, null)
        if (stored != null) {
            return decrypt(stored)
        }
        val identity = NativeBridge.nativeGenerateIdentity()
        if (identity.isEmpty()) {
            throw IllegalStateException("Native identity generation failed")
        }
        try {
            val wrapped = encrypt(identity)
            if (!prefs.edit().putString(KEY_WRAPPED_IDENTITY, wrapped).commit()) {
                throw IllegalStateException("Could not persist device identity")
            }
            return identity
        } catch (error: Throwable) {
            identity.fill(0)
            throw error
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
        val iv = cipher.iv
        val ciphertext = cipher.doFinal(plaintext)
        val blob = ByteArray(2 + iv.size + ciphertext.size)
        blob[0] = BLOB_VERSION
        blob[1] = iv.size.toByte()
        System.arraycopy(iv, 0, blob, 2, iv.size)
        System.arraycopy(ciphertext, 0, blob, 2 + iv.size, ciphertext.size)
        return Base64.getEncoder().encodeToString(blob)
    }

    private fun decrypt(encoded: String): ByteArray {
        val blob = try {
            Base64.getDecoder().decode(encoded)
        } catch (error: IllegalArgumentException) {
            throw IllegalStateException("Stored device identity is not valid base64", error)
        }
        if (blob.size < 3 || blob[0] != BLOB_VERSION) {
            throw IllegalStateException("Unsupported stored device identity format")
        }
        val ivLength = blob[1].toInt() and 0xFF
        if (ivLength == 0 || blob.size <= 2 + ivLength) {
            throw IllegalStateException("Stored device identity is truncated")
        }
        val iv = blob.copyOfRange(2, 2 + ivLength)
        val ciphertext = blob.copyOfRange(2 + ivLength, blob.size)
        return try {
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(
                Cipher.DECRYPT_MODE,
                wrappingKey(),
                GCMParameterSpec(GCM_TAG_BITS, iv),
            )
            cipher.doFinal(ciphertext)
        } catch (error: Throwable) {
            throw IllegalStateException("Could not decrypt stored device identity", error)
        }
    }
}
