package id.web.frendi.awandrive

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import android.util.Log
import java.security.KeyStore
import java.security.SecureRandom
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/** The Rust side (`src-tauri/src/mobile.rs`). Everything but `init` throws an IOException saying `code: detail`. */
object Native {
    init {
        System.loadLibrary("awan_drive_lib")
    }

    @JvmStatic private external fun init(dir: String, key: ByteArray)
    @JvmStatic external fun closeWebs()
    @JvmStatic external fun buckets(): String
    @JvmStatic external fun list(id: String, path: String): String
    @JvmStatic external fun stat(id: String, path: String): String
    @JvmStatic external fun download(id: String, path: String, target: String): String
    @JvmStatic external fun upload(id: String, source: String, path: String): String
    @JvmStatic external fun mkdir(id: String, path: String): String
    @JvmStatic external fun remove(id: String, path: String): String
    @JvmStatic external fun rename(id: String, from: String, to: String): String

    /** Open the app's storage. Called once, as soon as the process starts (`BucketsProvider.onCreate`). */
    fun start(context: Context) {
        val key = try {
            secretsKey(context)
        } catch (err: Exception) {
            // The app then says its saved secrets cannot be read. Nothing is overwritten, so a
            // later start may still open them.
            Log.e("AwanDrive", "the key of the saved secrets cannot be opened", err)
            ByteArray(0)
        }
        init(context.filesDir.absolutePath, key)
    }

    /**
     * The key of the saved secrets: random, and stored only encrypted with a key that never leaves
     * the phone's Keystore.
     */
    private fun secretsKey(context: Context): ByteArray {
        val prefs = context.getSharedPreferences("secrets", Context.MODE_PRIVATE)
        val keystore = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        val wrapping = keystore.getKey(ALIAS, null) as SecretKey?
        val saved = prefs.getString("key", null)
        if (saved != null && wrapping != null) {
            val bytes = Base64.decode(saved, Base64.NO_WRAP)
            val cipher = Cipher.getInstance(CIPHER)
            cipher.init(Cipher.DECRYPT_MODE, wrapping, GCMParameterSpec(128, bytes, 0, IV_SIZE))
            return cipher.doFinal(bytes, IV_SIZE, bytes.size - IV_SIZE)
        }
        val key = ByteArray(32).also { SecureRandom().nextBytes(it) }
        val cipher = Cipher.getInstance(CIPHER)
        cipher.init(Cipher.ENCRYPT_MODE, wrapping ?: newWrappingKey())
        val bytes = cipher.iv + cipher.doFinal(key)
        // Not `apply`: secrets encrypted with a key that was never written would be lost.
        check(prefs.edit().putString("key", Base64.encodeToString(bytes, Base64.NO_WRAP)).commit()) { "the key cannot be saved" }
        return key
    }

    private fun newWrappingKey(): SecretKey =
        KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore").run {
            init(
                KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                    .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                    .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                    .setKeySize(256)
                    .build(),
            )
            generateKey()
        }

    private const val ALIAS = "awan-drive"
    private const val CIPHER = "AES/GCM/NoPadding"
    private const val IV_SIZE = 12
}
