package dev.obuntu.companion.crypto

import java.nio.ByteBuffer
import java.nio.charset.StandardCharsets
import java.security.KeyPair
import java.security.PrivateKey
import java.security.SecureRandom
import javax.crypto.Cipher
import javax.crypto.KeyAgreement
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec
import org.bouncycastle.pqc.crypto.mlkem.MLKEMKeyGenerationParameters
import org.bouncycastle.pqc.crypto.mlkem.MLKEMKeyPairGenerator
import org.bouncycastle.pqc.crypto.mlkem.MLKEMParameters
import org.bouncycastle.pqc.crypto.mlkem.MLKEMPrivateKeyParameters
import org.bouncycastle.pqc.crypto.mlkem.MLKEMPublicKeyParameters

/** The two keys of one screen-viewing session: [video] from the computer, [input] to it. */
class ViewKeys(val video: ByteArray, val input: ByteArray)

/**
 * This phone's half of a screen-viewing session's keys: made for that session alone from P-256 and ML-KEM-768 together,
 * so a recording of it stays unreadable as long as either one holds. Matches companion/view.py (PROTOCOL.md section 9).
 */
class ViewHandshake private constructor(private val ec: KeyPair, private val kemPrivate: ByteArray, val kemPublic: ByteArray) {
    val ecPublic: ByteArray = ObuntuCrypto.pubRaw(ec.public)

    fun finish(computerEc: ByteArray, kemCiphertext: ByteArray, session: String): ViewKeys {
        require(kemCiphertext.size == ObuntuCrypto.MLKEM768_CT_LEN) { "Bad ML-KEM ciphertext" }
        val kemShared = ObuntuCrypto.mlkemDecapsulate(kemPrivate, kemCiphertext)
        kemPrivate.fill(0)
        return keys(ec.private, computerEc, kemShared, ecPublic + kemPublic + computerEc + kemCiphertext, session)
    }

    companion object {
        private const val INFO = "obuntu-phone/view/v1|"

        fun create(): ViewHandshake {
            val gen = MLKEMKeyPairGenerator()
            gen.init(MLKEMKeyGenerationParameters(SecureRandom(), MLKEMParameters.ml_kem_768))
            val kp = gen.generateKeyPair()
            return ViewHandshake(
                ObuntuCrypto.generateEphemeralP256(),
                (kp.private as MLKEMPrivateKeyParameters).encoded,
                (kp.public as MLKEMPublicKeyParameters).encoded
            )
        }

        internal fun keys(mine: PrivateKey, computerEc: ByteArray, kemShared: ByteArray, transcript: ByteArray, session: String): ViewKeys {
            val ka = KeyAgreement.getInstance("ECDH")
            ka.init(mine)
            ka.doPhase(ObuntuCrypto.pubFromRaw(computerEc), true)
            val ikm = ka.generateSecret() + kemShared
            val out = ObuntuCrypto.hkdfSha256(ikm, (INFO + session).toByteArray(StandardCharsets.UTF_8), 64, salt = ObuntuCrypto.sha256(transcript))
            ikm.fill(0)
            kemShared.fill(0)
            return ViewKeys(out.copyOfRange(0, 32), out.copyOfRange(32, 64))
        }
    }
}

/** Numbered records: one can't be dropped, repeated or reordered without the other side noticing. Not thread-safe. */
class RecordBox(key: ByteArray, session: String) {
    private val aes = SecretKeySpec(key, "AES")
    private val aad = session.toByteArray(StandardCharsets.UTF_8)
    private var n = 0L

    private fun cipher(mode: Int): Cipher = Cipher.getInstance("AES/GCM/NoPadding").apply {
        init(mode, aes, GCMParameterSpec(128, ByteBuffer.allocate(12).putInt(0).putLong(n++).array()))
        updateAAD(aad)
    }

    /** u32 length | AES-256-GCM(type byte + payload) */
    fun seal(type: Int, payload: ByteArray): ByteArray {
        val c = cipher(Cipher.ENCRYPT_MODE)
        val ct = c.doFinal(byteArrayOf(type.toByte()) + payload)
        return ByteBuffer.allocate(4 + ct.size).putInt(ct.size).put(ct).array()
    }

    /** A record without its length: [type byte, payload...]. Throws when it was changed or is out of order. */
    fun open(record: ByteArray): ByteArray = cipher(Cipher.DECRYPT_MODE).doFinal(record)
}
