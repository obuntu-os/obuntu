package dev.obuntu.companion.security

import android.content.Context
import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import android.util.Base64
import java.nio.ByteBuffer
import java.nio.CharBuffer
import java.nio.charset.StandardCharsets
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * "Approve with fingerprint": the computer password, kept on this phone only when the person chose it, encrypted with an
 * AES-256-GCM key that lives in the phone's secure hardware (Android Keystore) and can be used only right after a strong
 * biometric check, once per use. New fingerprints added to the phone invalidate the key (the password is then gone and
 * typed again). Nothing here is ever sent anywhere: the decrypted password is encrypted again, end to end, for the
 * computer, exactly like a typed one. One key and one entry per paired computer and account.
 */
object PasswordVault {
    private const val KEYSTORE = "AndroidKeyStore"
    private const val PREFS = "obuntu_password_vault"
    private const val GCM_TAG_BITS = 128

    private fun alias(hostId: String) = "obuntu_pw_$hostId"
    private fun entry(hostId: String, account: String) = "$hostId|$account"
    private fun prefs(ctx: Context) = ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
    private fun keyStore(): KeyStore = KeyStore.getInstance(KEYSTORE).apply { load(null) }

    /** True when a password for this computer and account is saved and its key still works. */
    fun has(ctx: Context, hostId: String, account: String): Boolean =
        prefs(ctx).contains(entry(hostId, account)) && keyStore().containsAlias(alias(hostId))

    /** Forget the saved password(s) of one computer (wrong password, unpairing, or the person turned it off). */
    fun forget(ctx: Context, hostId: String) {
        val p = prefs(ctx)
        p.edit().apply { p.all.keys.filter { it.startsWith("$hostId|") }.forEach { remove(it) } }.apply()
        runCatching { keyStore().deleteEntry(alias(hostId)) }
    }

    private fun key(hostId: String, create: Boolean): SecretKey? {
        (keyStore().getKey(alias(hostId), null) as? SecretKey)?.let { return it }
        if (!create) return null
        val spec = KeyGenParameterSpec.Builder(alias(hostId), KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .setUserAuthenticationRequired(true)
            .setInvalidatedByBiometricEnrollment(true)
            .apply {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                    setUserAuthenticationParameters(0, KeyProperties.AUTH_BIOMETRIC_STRONG)   // every use, fingerprint/face
                } else {
                    @Suppress("DEPRECATION")
                    setUserAuthenticationValidityDurationSeconds(-1)
                }
            }
            .build()
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE).apply { init(spec) }.generateKey()
    }

    /** A cipher to save a password with; the biometric prompt unlocks it. Null when the phone has no secure hardware key. */
    fun encryptCipher(hostId: String): Cipher? = try {
        Cipher.getInstance("AES/GCM/NoPadding").apply { init(Cipher.ENCRYPT_MODE, key(hostId, create = true)) }
    } catch (e: KeyPermanentlyInvalidatedException) {
        runCatching { keyStore().deleteEntry(alias(hostId)) }
        runCatching { Cipher.getInstance("AES/GCM/NoPadding").apply { init(Cipher.ENCRYPT_MODE, key(hostId, create = true)) } }.getOrNull()
    } catch (e: Exception) {
        null
    }

    /** A cipher to read the saved password with; null (and the entry forgotten) when the key was invalidated. */
    fun decryptCipher(ctx: Context, hostId: String, account: String): Cipher? {
        val stored = prefs(ctx).getString(entry(hostId, account), null) ?: return null
        val raw = Base64.decode(stored, Base64.NO_WRAP)
        if (raw.size < 13) return null
        val iv = raw.copyOfRange(0, 12)
        return try {
            Cipher.getInstance("AES/GCM/NoPadding").apply {
                init(Cipher.DECRYPT_MODE, key(hostId, create = false) ?: return null, GCMParameterSpec(GCM_TAG_BITS, iv))
            }
        } catch (e: KeyPermanentlyInvalidatedException) {
            forget(ctx, hostId)                      // new fingerprints: the old password cannot be read any more
            null
        } catch (e: Exception) {
            null
        }
    }

    /** Save [password] with a cipher the biometric prompt unlocked. The plain bytes are wiped. */
    fun save(ctx: Context, hostId: String, account: String, cipher: Cipher, password: CharArray) {
        val bytes = toBytes(password)
        try {
            val ct = cipher.doFinal(bytes)
            val out = cipher.iv + ct
            prefs(ctx).edit().putString(entry(hostId, account), Base64.encodeToString(out, Base64.NO_WRAP)).apply()
        } finally {
            bytes.fill(0)
        }
    }

    /** The saved password, read with a cipher the biometric prompt unlocked. The caller wipes the result. */
    fun read(ctx: Context, hostId: String, account: String, cipher: Cipher): CharArray? {
        val stored = prefs(ctx).getString(entry(hostId, account), null) ?: return null
        val raw = Base64.decode(stored, Base64.NO_WRAP)
        val plain = cipher.doFinal(raw.copyOfRange(12, raw.size))
        return try {
            val cb = StandardCharsets.UTF_8.decode(ByteBuffer.wrap(plain))
            CharArray(cb.remaining()).also { cb.get(it) }
        } finally {
            plain.fill(0)
        }
    }

    private fun toBytes(chars: CharArray): ByteArray {
        val bb = StandardCharsets.UTF_8.encode(CharBuffer.wrap(chars))
        return ByteArray(bb.remaining()).also { bb.get(it); if (bb.hasArray()) bb.array().fill(0) }
    }
}
