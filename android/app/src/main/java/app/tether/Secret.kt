package app.tether

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import java.io.File
import java.io.FileOutputStream
import java.security.KeyStore
import java.security.SecureRandom
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * The key that protects this device's identity and its list of PCs.
 *
 * It is random, and on disk only in a form that the Android Keystore of this very device can open.
 */
object Secret {
    private const val ALIAS = "tether"
    private const val NONCE = 12

    fun key(context: Context): ByteArray {
        val file = File(context.noBackupFilesDir, "key.bin")
        if (file.exists()) {
            val bytes = file.readBytes()
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.DECRYPT_MODE, wrapper(), GCMParameterSpec(128, bytes, 0, NONCE))
            return cipher.doFinal(bytes, NONCE, bytes.size - NONCE)
        }
        val key = ByteArray(32).also { SecureRandom().nextBytes(it) }
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, wrapper())
        val temporary = File(file.path + ".tmp")
        // To the disk before it gets its name. Without the key, every pairing would be lost.
        FileOutputStream(temporary).use {
            it.write(cipher.iv + cipher.doFinal(key))
            it.fd.sync()
        }
        check(temporary.renameTo(file)) { "the key could not be saved" }
        return key
    }

    private fun wrapper(): SecretKey {
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (store.getKey(ALIAS, null) as? SecretKey)?.let { return it }
        val purposes = KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT
        val spec = KeyGenParameterSpec.Builder(ALIAS, purposes)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .build()
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        generator.init(spec)
        return generator.generateKey()
    }
}
