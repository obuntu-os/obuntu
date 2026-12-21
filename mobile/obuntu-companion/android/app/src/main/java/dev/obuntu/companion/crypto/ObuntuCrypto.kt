package dev.obuntu.companion.crypto

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import java.io.ByteArrayOutputStream
import java.math.BigInteger
import java.nio.ByteBuffer
import java.nio.CharBuffer
import java.nio.charset.StandardCharsets
import java.security.AlgorithmParameters
import java.security.KeyFactory
import java.security.KeyPair
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.MessageDigest
import java.security.PrivateKey
import java.security.PublicKey
import java.security.SecureRandom
import java.security.Signature
import java.security.interfaces.ECPublicKey
import java.security.spec.ECGenParameterSpec
import java.security.spec.ECParameterSpec
import java.security.spec.ECPoint
import java.security.spec.ECPrivateKeySpec
import java.security.spec.ECPublicKeySpec
import java.util.Base64
import javax.crypto.Cipher
import javax.crypto.KeyAgreement
import javax.crypto.Mac
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec
import org.bouncycastle.pqc.crypto.mlkem.MLKEMExtractor
import org.bouncycastle.pqc.crypto.mlkem.MLKEMGenerator
import org.bouncycastle.pqc.crypto.mlkem.MLKEMParameters
import org.bouncycastle.pqc.crypto.mlkem.MLKEMPrivateKeyParameters
import org.bouncycastle.pqc.crypto.mlkem.MLKEMPublicKeyParameters

/**
 * Cryptographic primitives matching overlay/usr/local/lib/obuntu/companion/core.py
 * and overlay/usr/share/obuntu/phone/crypto.js byte-for-byte.
 *
 * - Device signing key: non-extractable ECDSA P-256 in AndroidKeyStore (or JCA for JVM tests).
 * - Signatures: raw 64-byte IEEE P1363 (r || s), base64url without padding.
 * - Password encryption: ephemeral ECDH P-256 + HKDF-SHA256 + AES-256-GCM with AAD, and (when the computer
 *   offers it) the post-quantum hybrid: ML-KEM-768 (FIPS 203, BouncyCastle) + P-256, see PROTOCOL.md section 5a.
 */
object ObuntuCrypto {
    const val PW_INFO_PREFIX = "obuntu-phone/pw/v1|"
    const val PW_INFO_PREFIX_PQ = "obuntu-phone/pw/v2-mlkem768-p256|"
    const val PQ_TAG: Byte = 0x02
    const val MLKEM768_PUB_LEN = 1184
    const val MLKEM768_CT_LEN = 1088
    private const val ANDROID_KEYSTORE = "AndroidKeyStore"
    private const val CURVE_NAME = "secp256r1"
    private val rng = SecureRandom()

    val p256Params: ECParameterSpec by lazy {
        val params = AlgorithmParameters.getInstance("EC")
        params.init(ECGenParameterSpec(CURVE_NAME))
        params.getParameterSpec(ECParameterSpec::class.java)
    }

    fun b64u(bytes: ByteArray): String =
        Base64.getUrlEncoder().withoutPadding().encodeToString(bytes)

    fun unb64u(text: String): ByteArray =
        Base64.getUrlDecoder().decode(text.trim())

    fun sha256(bytes: ByteArray): ByteArray =
        MessageDigest.getInstance("SHA-256").digest(bytes)

    fun hexLower(bytes: ByteArray): String =
        bytes.joinToString("") { "%02x".format(it) }

    fun nonce(): String {
        val buf = ByteArray(16)
        rng.nextBytes(buf)
        return b64u(buf)
    }

    /** 128-bit computer identity fingerprint carried in the pairing QR (`k`). */
    fun fingerprint(identityPubRaw: ByteArray): String =
        b64u(sha256(identityPubRaw).copyOfRange(0, 16))

    /** Standard RFC 7469 / OkHttp SPKI pin (`sha256/<base64>`). */
    fun spkiPin(pubKey: PublicKey): String =
        "sha256/" + Base64.getEncoder().encodeToString(sha256(pubKey.encoded))

    // ---- Key generation & AndroidKeyStore management

    fun generateOrLoadKeystoreKey(alias: String): KeyPair {
        val ks = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }
        if (ks.containsAlias(alias)) {
            val priv = ks.getKey(alias, null) as PrivateKey
            val pub = ks.getCertificate(alias).publicKey
            return KeyPair(pub, priv)
        }
        val kpg = KeyPairGenerator.getInstance(KeyProperties.KEY_ALGORITHM_EC, ANDROID_KEYSTORE)
        val spec = KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_SIGN)
            .setAlgorithmParameterSpec(ECGenParameterSpec(CURVE_NAME))
            .setDigests(KeyProperties.DIGEST_SHA256)
            .build()
        kpg.initialize(spec)
        return kpg.generateKeyPair()
    }

    fun deleteKeystoreKey(alias: String) {
        runCatching {
            val ks = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }
            if (ks.containsAlias(alias)) ks.deleteEntry(alias)
        }
    }

    fun generateEphemeralP256(): KeyPair {
        val kpg = KeyPairGenerator.getInstance("EC")
        kpg.initialize(ECGenParameterSpec(CURVE_NAME), rng)
        return kpg.generateKeyPair()
    }

    fun privateKeyFromScalar(scalarHex: String): PrivateKey {
        val s = BigInteger(scalarHex, 16)
        return KeyFactory.getInstance("EC").generatePrivate(ECPrivateKeySpec(s, p256Params))
    }

    /** Encode an EC P-256 public key as 65-byte uncompressed X9.62 point: 0x04 || X(32) || Y(32). */
    fun pubRaw(pub: PublicKey): ByteArray {
        val ecPub = pub as ECPublicKey
        val x = bigIntToFixed32(ecPub.w.affineX)
        val y = bigIntToFixed32(ecPub.w.affineY)
        return ByteArray(65).apply {
            this[0] = 0x04
            System.arraycopy(x, 0, this, 1, 32)
            System.arraycopy(y, 0, this, 33, 32)
        }
    }

    /** Decode a 65-byte uncompressed X9.62 P-256 public key. */
    fun pubFromRaw(raw: ByteArray): ECPublicKey {
        require(raw.size == 65 && raw[0] == 0x04.toByte()) { "Expected 65-byte uncompressed P-256 point" }
        val x = BigInteger(1, raw.copyOfRange(1, 33))
        val y = BigInteger(1, raw.copyOfRange(33, 65))
        return KeyFactory.getInstance("EC").generatePublic(ECPublicKeySpec(ECPoint(x, y), p256Params)) as ECPublicKey
    }

    // ---- Canonical protocol messages

    fun requestMessage(
        method: String,
        path: String,
        ts: String,
        nonce: String,
        body: ByteArray,
        session: String
    ): ByteArray = listOf("req", method, path, ts, nonce, hexLower(sha256(body)), session)
        .joinToString("\n")
        .toByteArray(StandardCharsets.UTF_8)

    fun responseMessage(nonce: String, status: Int, body: ByteArray): ByteArray =
        listOf("resp", nonce, status.toString(), hexLower(sha256(body)))
            .joinToString("\n")
            .toByteArray(StandardCharsets.UTF_8)

    fun pairMessage(token: String, name: String, nonce: String): ByteArray =
        listOf("pair", token, name, nonce)
            .joinToString("\n")
            .toByteArray(StandardCharsets.UTF_8)

    fun encMessage(encPubRaw: ByteArray): ByteArray =
        "enc\n".toByteArray(StandardCharsets.UTF_8) + encPubRaw

    fun pairBind(token: String, nonce: String): String = "pair|$token|$nonce"

    fun bindId(vararg parts: String): String {
        val md = MessageDigest.getInstance("SHA-256")
        for (p in parts) {
            val bytes = p.toByteArray(StandardCharsets.UTF_8)
            md.update(ByteBuffer.allocate(4).putInt(bytes.size).array())
            md.update(bytes)
        }
        return b64u(md.digest().copyOfRange(0, 18))
    }

    // ---- ECDSA P-256 (raw 64-byte r || s wire format)

    fun sign(privateKey: PrivateKey, msg: ByteArray): ByteArray {
        val sig = Signature.getInstance("SHA256withECDSA")
        sig.initSign(privateKey)
        sig.update(msg)
        return derToRaw64(sig.sign())
    }

    fun verify(pubRawBytes: ByteArray, msg: ByteArray, rawSig64: ByteArray): Boolean {
        if (pubRawBytes.size != 65 || rawSig64.size != 64) return false
        return runCatching {
            val sig = Signature.getInstance("SHA256withECDSA")
            sig.initVerify(pubFromRaw(pubRawBytes))
            sig.update(msg)
            sig.verify(raw64ToDer(rawSig64))
        }.getOrDefault(false)
    }

    // ---- End-to-end password encryption: ECDH P-256 + HKDF-SHA256 + AES-256-GCM

    fun passwordKey(sharedSecret: ByteArray, aad: String): ByteArray {
        val info = (PW_INFO_PREFIX + aad).toByteArray(StandardCharsets.UTF_8)
        return hkdfSha256(sharedSecret, info, 32)
    }

    /**
     * Encrypts [passwordChars] end-to-end for the computer's [encPubRaw] key bound to [aad].
     * Always zeroes [passwordChars] and all intermediate secret buffers before returning.
     *
     * Output wire format: eph_pub_raw(65) || iv(12) || aes_gcm_ciphertext_and_tag.
     */
    fun encryptPassword(encPubRaw: ByteArray, passwordChars: CharArray, aad: String): ByteArray {
        val eph = generateEphemeralP256()
        val iv = ByteArray(12).also { rng.nextBytes(it) }
        val plainBytes = charsToUtf8Bytes(passwordChars)
        passwordChars.fill('\u0000')
        return try {
            encryptPasswordWithParams(encPubRaw, plainBytes, aad, eph, iv)
        } finally {
            plainBytes.fill(0)
        }
    }

    /** Deterministic helper used by encryptPassword and by cryptographic test-vector verification. */
    fun encryptPasswordWithParams(
        encPubRaw: ByteArray,
        plaintextUtf8: ByteArray,
        aad: String,
        ephemeralKeyPair: KeyPair,
        iv12: ByteArray
    ): ByteArray {
        require(iv12.size == 12) { "AES-GCM IV must be 12 bytes" }
        val ka = KeyAgreement.getInstance("ECDH")
        ka.init(ephemeralKeyPair.private)
        ka.doPhase(pubFromRaw(encPubRaw), true)
        val shared = ka.generateSecret()
        val aesKey = passwordKey(shared, aad)
        return try {
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.ENCRYPT_MODE, SecretKeySpec(aesKey, "AES"), GCMParameterSpec(128, iv12))
            cipher.updateAAD(aad.toByteArray(StandardCharsets.UTF_8))
            val ctAndTag = cipher.doFinal(plaintextUtf8)
            pubRaw(ephemeralKeyPair.public) + iv12 + ctAndTag
        } finally {
            shared.fill(0)
            aesKey.fill(0)
        }
    }

    // ---- Post-quantum hybrid: ML-KEM-768 + P-256 (PROTOCOL.md section 5a)

    /** What the computer's identity key signs so the phone trusts its ML-KEM key (like encMessage). */
    fun kemMessage(kemPubRaw: ByteArray): ByteArray = "kem\n".toByteArray(StandardCharsets.UTF_8) + kemPubRaw

    fun passwordKeyPq(ecdhShared: ByteArray, kemShared: ByteArray, ephPubRaw: ByteArray, kemCt: ByteArray, aad: String): ByteArray {
        val ikm = ecdhShared + kemShared
        return try {
            hkdfSha256(ikm, (PW_INFO_PREFIX_PQ + aad).toByteArray(StandardCharsets.UTF_8), 32, salt = sha256(ephPubRaw + kemCt))
        } finally {
            ikm.fill(0)
        }
    }

    /** ML-KEM-768 encapsulation to the computer's key: (ciphertext 1088 bytes, shared secret 32 bytes). */
    fun mlkemEncapsulate(kemPubRaw: ByteArray): Pair<ByteArray, ByteArray> {
        require(kemPubRaw.size == MLKEM768_PUB_LEN) { "ML-KEM-768 public keys are 1184 bytes" }
        val enc = MLKEMGenerator(rng).generateEncapsulated(MLKEMPublicKeyParameters(MLKEMParameters.ml_kem_768, kemPubRaw))
        return Pair(enc.encapsulation, enc.secret)
    }

    /** Decapsulation from a 64-byte seed or the 2400-byte private key (unit tests only: the phone never holds one). */
    fun mlkemDecapsulate(privOrSeed: ByteArray, ct: ByteArray): ByteArray =
        MLKEMExtractor(MLKEMPrivateKeyParameters(MLKEMParameters.ml_kem_768, privOrSeed)).extractSecret(ct)

    /**
     * Post-quantum hybrid password blob: 0x02 || eph_pub(65) || ML-KEM-768 ciphertext(1088) || iv(12) || AES-GCM.
     * Stays confidential as long as either P-256 or ML-KEM-768 holds. Zeroes [passwordChars] and every secret.
     */
    fun encryptPasswordPq(encPubRaw: ByteArray, kemPubRaw: ByteArray, passwordChars: CharArray, aad: String): ByteArray {
        val eph = generateEphemeralP256()
        val iv = ByteArray(12).also { rng.nextBytes(it) }
        val plainBytes = charsToUtf8Bytes(passwordChars)
        passwordChars.fill('\u0000')
        val (kemCt, kemShared) = mlkemEncapsulate(kemPubRaw)
        return try {
            encryptPasswordPqWithParams(encPubRaw, kemCt, kemShared, plainBytes, aad, eph, iv)
        } finally {
            plainBytes.fill(0)
            kemShared.fill(0)
        }
    }

    /** Deterministic half of encryptPasswordPq (the KEM part done already): used by the test vectors. */
    fun encryptPasswordPqWithParams(
        encPubRaw: ByteArray,
        kemCt: ByteArray,
        kemShared: ByteArray,
        plaintextUtf8: ByteArray,
        aad: String,
        ephemeralKeyPair: KeyPair,
        iv12: ByteArray
    ): ByteArray {
        require(iv12.size == 12) { "AES-GCM IV must be 12 bytes" }
        require(kemCt.size == MLKEM768_CT_LEN) { "ML-KEM-768 ciphertexts are 1088 bytes" }
        val ka = KeyAgreement.getInstance("ECDH")
        ka.init(ephemeralKeyPair.private)
        ka.doPhase(pubFromRaw(encPubRaw), true)
        val shared = ka.generateSecret()
        val ephPub = pubRaw(ephemeralKeyPair.public)
        val aesKey = passwordKeyPq(shared, kemShared, ephPub, kemCt, aad)
        return try {
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.ENCRYPT_MODE, SecretKeySpec(aesKey, "AES"), GCMParameterSpec(128, iv12))
            cipher.updateAAD(aad.toByteArray(StandardCharsets.UTF_8))
            byteArrayOf(PQ_TAG) + ephPub + kemCt + iv12 + cipher.doFinal(plaintextUtf8)
        } finally {
            shared.fill(0)
            aesKey.fill(0)
        }
    }

    /** Hybrid when the computer published a (signature-checked) ML-KEM key, otherwise the phase-1 scheme. */
    fun encryptPasswordFor(encPubRaw: ByteArray, kemPubRaw: ByteArray?, passwordChars: CharArray, aad: String): ByteArray =
        if (kemPubRaw != null && kemPubRaw.size == MLKEM768_PUB_LEN) encryptPasswordPq(encPubRaw, kemPubRaw, passwordChars, aad)
        else encryptPassword(encPubRaw, passwordChars, aad)

    /** Decrypt helper (used in unit tests to validate test-vectors.json round-trips). */
    fun decryptPassword(encPrivateKey: PrivateKey, blob: ByteArray, aad: String): ByteArray? {
        if (blob.size < 65 + 12 + 16 + 1) return null
        val ephPub = runCatching { pubFromRaw(blob.copyOfRange(0, 65)) }.getOrNull() ?: return null
        val iv = blob.copyOfRange(65, 77)
        val ctAndTag = blob.copyOfRange(77, blob.size)
        val ka = KeyAgreement.getInstance("ECDH")
        ka.init(encPrivateKey)
        ka.doPhase(ephPub, true)
        val shared = ka.generateSecret()
        val aesKey = passwordKey(shared, aad)
        return try {
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.DECRYPT_MODE, SecretKeySpec(aesKey, "AES"), GCMParameterSpec(128, iv))
            cipher.updateAAD(aad.toByteArray(StandardCharsets.UTF_8))
            cipher.doFinal(ctAndTag)
        } catch (_: Exception) {
            null
        } finally {
            shared.fill(0)
            aesKey.fill(0)
        }
    }

    // ---- Internal RFC 5869 HKDF-SHA256 & ASN.1 DER <-> P1363 helpers

    internal fun hkdfSha256(ikm: ByteArray, info: ByteArray, length: Int, salt: ByteArray? = null): ByteArray {
        require(length in 1..(255 * 32))
        val mac = Mac.getInstance("HmacSHA256")
        val saltKey = if (salt == null || salt.isEmpty()) ByteArray(32) else salt
        mac.init(SecretKeySpec(saltKey, "HmacSHA256"))
        val prk = mac.doFinal(ikm)
        val out = ByteArrayOutputStream(length)
        var t = ByteArray(0)
        var counter: Byte = 1
        try {
            while (out.size() < length) {
                mac.init(SecretKeySpec(prk, "HmacSHA256"))
                mac.update(t)
                mac.update(info)
                mac.update(counter)
                t = mac.doFinal()
                val take = minOf(t.size, length - out.size())
                out.write(t, 0, take)
                counter = (counter + 1).toByte()
            }
            return out.toByteArray()
        } finally {
            prk.fill(0)
            t.fill(0)
        }
    }

    private fun charsToUtf8Bytes(chars: CharArray): ByteArray {
        val bb = StandardCharsets.UTF_8.encode(CharBuffer.wrap(chars))
        val out = ByteArray(bb.remaining())
        bb.get(out)
        if (bb.hasArray()) bb.array().fill(0)
        return out
    }

    private fun bigIntToFixed32(value: BigInteger): ByteArray {
        val bytes = value.toByteArray()
        val out = ByteArray(32)
        when {
            bytes.size == 32 -> System.arraycopy(bytes, 0, out, 0, 32)
            bytes.size < 32 -> System.arraycopy(bytes, 0, out, 32 - bytes.size, bytes.size)
            bytes.size == 33 && bytes[0] == 0.toByte() -> System.arraycopy(bytes, 1, out, 0, 32)
            else -> throw IllegalArgumentException("P-256 coordinate out of range")
        }
        return out
    }

    internal fun derToRaw64(der: ByteArray): ByteArray {
        require(der.size >= 8 && der[0] == 0x30.toByte()) { "Invalid DER ECDSA signature" }
        var offset = 2
        if ((der[1].toInt() and 0x80) != 0) {
            offset += der[1].toInt() and 0x7f
        }
        require(der[offset] == 0x02.toByte()) { "Missing r INTEGER" }
        val rLen = der[offset + 1].toInt() and 0xff
        val r = BigInteger(1, der.copyOfRange(offset + 2, offset + 2 + rLen))
        offset += 2 + rLen
        require(der[offset] == 0x02.toByte()) { "Missing s INTEGER" }
        val sLen = der[offset + 1].toInt() and 0xff
        val s = BigInteger(1, der.copyOfRange(offset + 2, offset + 2 + sLen))
        return bigIntToFixed32(r) + bigIntToFixed32(s)
    }

    internal fun raw64ToDer(raw: ByteArray): ByteArray {
        require(raw.size == 64) { "Expected 64-byte raw ECDSA signature" }
        val rBytes = BigInteger(1, raw.copyOfRange(0, 32)).toByteArray()
        val sBytes = BigInteger(1, raw.copyOfRange(32, 64)).toByteArray()
        val seqLen = 2 + rBytes.size + 2 + sBytes.size
        val out = ByteArrayOutputStream(seqLen + 3)
        out.write(0x30)
        if (seqLen >= 0x80) {
            out.write(0x81)
        }
        out.write(seqLen)
        out.write(0x02)
        out.write(rBytes.size)
        out.write(rBytes)
        out.write(0x02)
        out.write(sBytes.size)
        out.write(sBytes)
        return out.toByteArray()
    }
}
