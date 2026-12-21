package dev.obuntu.companion

import dev.obuntu.companion.crypto.ObuntuCrypto
import dev.obuntu.companion.model.QrPairingPayload
import dev.obuntu.companion.model.SseEvent
import dev.obuntu.companion.net.CompanionApi
import org.json.JSONObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File
import java.nio.charset.StandardCharsets
import java.security.KeyPair

/**
 * Verifies ObuntuCrypto and QrPairingPayload byte-for-byte against mobile/obuntu-companion/test-vectors.json.
 */
class ObuntuCryptoTest {
    private fun loadVectors(): JSONObject {
        val candidates = listOf(
            File("../../test-vectors.json"),
            File("../test-vectors.json"),
            File("test-vectors.json")
        )
        val file = candidates.firstOrNull { it.isFile }
            ?: error("Could not locate mobile/obuntu-companion/test-vectors.json")
        return JSONObject(file.readText(StandardCharsets.UTF_8))
    }

    private fun hexToBytes(hex: String): ByteArray =
        ByteArray(hex.length / 2) { i -> hex.substring(i * 2, i * 2 + 2).toInt(16).toByte() }

    @Test
    fun verifiesKeysFingerprintsAndSignatures() {
        val v = loadVectors()
        val idKey = v.getJSONObject("keys").getJSONObject("identity")
        val encKey = v.getJSONObject("keys").getJSONObject("enc")
        val devKey = v.getJSONObject("keys").getJSONObject("device")

        val idPub = ObuntuCrypto.unb64u(idKey.getString("public_raw_b64u"))
        val encPub = ObuntuCrypto.unb64u(encKey.getString("public_raw_b64u"))
        val devPub = ObuntuCrypto.unb64u(devKey.getString("public_raw_b64u"))

        assertEquals(idKey.getString("fingerprint"), ObuntuCrypto.fingerprint(idPub))
        assertEquals(idKey.getString("tls_spki_pin"), ObuntuCrypto.spkiPin(ObuntuCrypto.pubFromRaw(idPub)))
        assertTrue(ObuntuCrypto.verify(idPub, ObuntuCrypto.encMessage(encPub), ObuntuCrypto.unb64u(encKey.getString("enc_sig_b64u"))))

        val pair = v.getJSONObject("pairing")
        val pairMsg = ObuntuCrypto.pairMessage(pair.getString("token"), pair.getString("name"), pair.getString("nonce"))
        assertEquals(pair.getString("pair_message_utf8"), String(pairMsg, StandardCharsets.UTF_8))
        assertTrue(ObuntuCrypto.verify(devPub, pairMsg, ObuntuCrypto.unb64u(pair.getString("pair_sig_b64u"))))

        val sr = v.getJSONObject("signed_request_response")
        val reqMsg = ObuntuCrypto.requestMessage(
            sr.getString("method"),
            sr.getString("path"),
            sr.getString("ts"),
            sr.getString("nonce"),
            sr.getString("body_utf8").toByteArray(StandardCharsets.UTF_8),
            sr.getString("session")
        )
        assertEquals(sr.getString("request_message_utf8"), String(reqMsg, StandardCharsets.UTF_8))
        assertTrue(ObuntuCrypto.verify(devPub, reqMsg, ObuntuCrypto.unb64u(sr.getString("request_sig_b64u"))))

        val respMsg = ObuntuCrypto.responseMessage(
            sr.getString("nonce"),
            sr.getInt("response_status"),
            sr.getString("response_body_utf8").toByteArray(StandardCharsets.UTF_8)
        )
        assertEquals(sr.getString("response_message_utf8"), String(respMsg, StandardCharsets.UTF_8))
        assertTrue(ObuntuCrypto.verify(idPub, respMsg, ObuntuCrypto.unb64u(sr.getString("response_sig_b64u"))))
    }

    @Test
    fun verifiesAadBoundPasswordEncryptionRoundTrip() {
        val v = loadVectors()
        val encKey = v.getJSONObject("keys").getJSONObject("enc")
        val encPriv = ObuntuCrypto.privateKeyFromScalar(encKey.getString("private_scalar_hex"))
        val encPub = ObuntuCrypto.unb64u(encKey.getString("public_raw_b64u"))

        val sys = v.getJSONObject("system_auth_password")
        val computedBindId = ObuntuCrypto.bindId(
            sys.getString("card_nonce"),
            sys.getString("action_id"),
            sys.getString("polkit_cookie")
        )
        assertEquals(sys.getString("bind_id"), computedBindId)

        val ephPriv = ObuntuCrypto.privateKeyFromScalar(sys.getString("ephemeral_private_scalar_hex"))
        val ephPub = ObuntuCrypto.pubFromRaw(ObuntuCrypto.unb64u(sys.getString("ephemeral_public_raw_b64u")))
        val blob = ObuntuCrypto.encryptPasswordWithParams(
            encPubRaw = encPub,
            plaintextUtf8 = sys.getString("password_utf8").toByteArray(StandardCharsets.UTF_8),
            aad = computedBindId,
            ephemeralKeyPair = KeyPair(ephPub, ephPriv),
            iv12 = hexToBytes(sys.getString("iv_hex"))
        )
        assertEquals(sys.getString("ct_b64u"), ObuntuCrypto.b64u(blob))

        val decrypted = ObuntuCrypto.decryptPassword(encPriv, blob, computedBindId)
        assertNotNull(decrypted)
        assertArrayEquals(sys.getString("password_utf8").toByteArray(StandardCharsets.UTF_8), decrypted)
        assertNull(ObuntuCrypto.decryptPassword(encPriv, blob, computedBindId + "tampered"))
    }

    @Test
    fun parsesBothQrFormats() {
        val v = loadVectors()
        val qrs = v.getJSONObject("qr_uris")
        val exp = qrs.getJSONObject("expected")

        val pwa = QrPairingPayload.parse(qrs.getString("https_pwa"))
        assertNotNull(pwa)
        assertEquals(exp.getString("base_url"), pwa!!.baseUrl)
        assertEquals(exp.getString("token"), pwa.token)
        assertEquals(exp.getString("k"), pwa.identityFingerprint)

        val nativeQr = QrPairingPayload.parse(qrs.getString("obp1_native"))
        assertNotNull(nativeQr)
        assertEquals(exp.getString("base_url"), nativeQr!!.baseUrl)
        assertEquals(exp.getString("token"), nativeQr.token)
        assertEquals(exp.getString("k"), nativeQr.identityFingerprint)
        assertEquals(exp.getString("pin_b64u"), nativeQr.spkiPinB64u)
        assertFalse(ObuntuCrypto.verify(ByteArray(65), ByteArray(4), ByteArray(64)))
    }

    @Test
    fun verifiesPairingPasswordAndSseFrames() {
        val v = loadVectors()
        val idPub = ObuntuCrypto.unb64u(v.getJSONObject("keys").getJSONObject("identity").getString("public_raw_b64u"))
        val encKey = v.getJSONObject("keys").getJSONObject("enc")
        val encPriv = ObuntuCrypto.privateKeyFromScalar(encKey.getString("private_scalar_hex"))
        val encPub = ObuntuCrypto.unb64u(encKey.getString("public_raw_b64u"))

        val pair = v.getJSONObject("pairing")
        val pairBind = ObuntuCrypto.pairBind(pair.getString("token"), pair.getString("nonce"))
        assertEquals(pair.getString("pair_bind"), pairBind)
        val ephPriv = ObuntuCrypto.privateKeyFromScalar(pair.getString("ephemeral_private_scalar_hex"))
        val ephPub = ObuntuCrypto.pubFromRaw(ObuntuCrypto.unb64u(pair.getString("ephemeral_public_raw_b64u")))
        val blob = ObuntuCrypto.encryptPasswordWithParams(
            encPubRaw = encPub,
            plaintextUtf8 = pair.getString("password_utf8").toByteArray(StandardCharsets.UTF_8),
            aad = pairBind,
            ephemeralKeyPair = KeyPair(ephPub, ephPriv),
            iv12 = hexToBytes(pair.getString("iv_hex"))
        )
        assertEquals(pair.getString("pw_blob_b64u"), ObuntuCrypto.b64u(blob))
        assertArrayEquals(
            pair.getString("password_utf8").toByteArray(StandardCharsets.UTF_8),
            ObuntuCrypto.decryptPassword(encPriv, blob, pairBind)
        )

        val sse = v.getJSONObject("sse")
        val handshakeMsg = ObuntuCrypto.responseMessage(
            sse.getString("handshake_nonce"),
            200,
            "text/event-stream".toByteArray(StandardCharsets.UTF_8)
        )
        assertEquals(sse.getString("handshake_message_utf8"), String(handshakeMsg, StandardCharsets.UTF_8))
        assertTrue(ObuntuCrypto.verify(idPub, handshakeMsg, ObuntuCrypto.unb64u(sse.getString("handshake_sig_b64u"))))

        val frames = sse.getJSONObject("frames")
        val cardFrame = frames.getString("card")
        val cardData = cardFrame.lineSequence().first { it.startsWith("data:") }.substring(5).trim()
        val parsedCard = CompanionApi.parseSseFrame("card", cardData) as? SseEvent.Card
        assertNotNull(parsedCard)
        assertEquals("system-auth", parsedCard!!.card.kind)
        assertEquals("pkexec", parsedCard.card.program)
    }

    @Test
    fun postQuantumHybridMatchesTheComputerByteForByte() {
        val v = loadVectors()
        val pq = v.getJSONObject("post_quantum_password")
        val keys = v.getJSONObject("keys")
        val sys = v.getJSONObject("system_auth_password")
        val idPub = ObuntuCrypto.unb64u(keys.getJSONObject("identity").getString("public_raw_b64u"))
        val encPub = ObuntuCrypto.unb64u(keys.getJSONObject("enc").getString("public_raw_b64u"))
        val kemPub = ObuntuCrypto.unb64u(pq.getString("mlkem768_public_b64u"))
        assertEquals(ObuntuCrypto.MLKEM768_PUB_LEN, kemPub.size)
        // the computer's identity key vouches for its ML-KEM key
        assertTrue(ObuntuCrypto.verify(idPub, ObuntuCrypto.kemMessage(kemPub), ObuntuCrypto.unb64u(pq.getString("kem_sig_b64u"))))
        assertFalse(ObuntuCrypto.verify(idPub, ObuntuCrypto.kemMessage(kemPub.copyOf().also { it[0] = (it[0].toInt() xor 1).toByte() }),
            ObuntuCrypto.unb64u(pq.getString("kem_sig_b64u"))))

        // FIPS 203 interop: Bouncy Castle opens the ciphertext OpenSSL 3.5 made, from the seed and from the full key
        val ct = ObuntuCrypto.unb64u(pq.getString("mlkem_ct_b64u"))
        val expectShared = hexToBytes(pq.getString("mlkem_shared_hex"))
        assertArrayEquals(expectShared, ObuntuCrypto.mlkemDecapsulate(hexToBytes(pq.getString("mlkem768_seed_hex")), ct))
        assertArrayEquals(expectShared, ObuntuCrypto.mlkemDecapsulate(ObuntuCrypto.unb64u(pq.getString("mlkem768_private_b64u")), ct))

        // the hybrid KDF and the blob, byte for byte
        val ephPriv = ObuntuCrypto.privateKeyFromScalar(sys.getString("ephemeral_private_scalar_hex"))
        val ephPub = ObuntuCrypto.pubFromRaw(ObuntuCrypto.unb64u(sys.getString("ephemeral_public_raw_b64u")))
        val key = ObuntuCrypto.passwordKeyPq(hexToBytes(pq.getString("ecdh_shared_hex")), expectShared,
            ObuntuCrypto.unb64u(sys.getString("ephemeral_public_raw_b64u")), ct, pq.getString("aad"))
        assertEquals(pq.getString("hkdf_key_hex"), key.joinToString("") { "%02x".format(it) })
        val blob = ObuntuCrypto.encryptPasswordPqWithParams(
            encPubRaw = encPub,
            kemCt = ct,
            kemShared = expectShared.copyOf(),
            plaintextUtf8 = pq.getString("password_utf8").toByteArray(StandardCharsets.UTF_8),
            aad = pq.getString("aad"),
            ephemeralKeyPair = KeyPair(ephPub, ephPriv),
            iv12 = hexToBytes(pq.getString("iv_hex"))
        )
        assertEquals(pq.getString("blob_b64u"), ObuntuCrypto.b64u(blob))
        assertEquals(ObuntuCrypto.PQ_TAG, blob[0])
    }

    @Test
    fun postQuantumEncapsulationRoundTrips() {
        val v = loadVectors()
        val pq = v.getJSONObject("post_quantum_password")
        val kemPub = ObuntuCrypto.unb64u(pq.getString("mlkem768_public_b64u"))
        val (ct, shared) = ObuntuCrypto.mlkemEncapsulate(kemPub)
        assertEquals(ObuntuCrypto.MLKEM768_CT_LEN, ct.size)
        assertArrayEquals(shared, ObuntuCrypto.mlkemDecapsulate(hexToBytes(pq.getString("mlkem768_seed_hex")), ct))
        val encPub = ObuntuCrypto.unb64u(v.getJSONObject("keys").getJSONObject("enc").getString("public_raw_b64u"))
        val blob = ObuntuCrypto.encryptPasswordFor(encPub, kemPub, "hunter2".toCharArray(), "card")
        assertEquals(ObuntuCrypto.PQ_TAG, blob[0])
        assertEquals(1 + 65 + 1088 + 12 + 7 + 16, blob.size)
        val classical = ObuntuCrypto.encryptPasswordFor(encPub, null, "hunter2".toCharArray(), "card")
        assertEquals(0x04.toByte(), classical[0])
    }

    @Test
    fun pairingLinkCarriesEveryAddressAndTheAppCanSwitch() {
        val qr = QrPairingPayload.parse("https://192.168.1.9:47800/pair#t=TOKEN12345&k=abcdefghijklmnopqrstuv&h=100.64.1.2:47800,[fd7a:115c:a1e0::1]:47800")
        assertNotNull(qr)
        assertEquals(
            listOf("https://192.168.1.9:47800", "https://100.64.1.2:47800", "https://[fd7a:115c:a1e0::1]:47800"),
            qr!!.allBaseUrls()
        )
        val noAlt = QrPairingPayload.parse("https://192.168.1.9:47800/pair#t=TOKEN12345&k=abcdefghijklmnopqrstuv")
        assertEquals(listOf("https://192.168.1.9:47800"), noAlt!!.allBaseUrls())

        val host = dev.obuntu.companion.model.PairedHost(
            deviceId = "0123456789abcdef", deviceName = "PC", baseUrl = "https://192.168.1.9:47800", keyAlias = "k",
            srvPubB64u = "s", encPubB64u = "e", altBaseUrls = listOf("https://100.64.1.2:47800")
        )
        val moved = host.nextAddress()!!
        assertEquals("https://100.64.1.2:47800", moved.baseUrl)
        assertEquals(listOf("https://192.168.1.9:47800"), moved.altBaseUrls)
        assertEquals("https://192.168.1.9:47800", moved.nextAddress()!!.baseUrl)
        assertNull(host.copy(altBaseUrls = emptyList()).nextAddress())
        // survives saving
        assertEquals(host, dev.obuntu.companion.model.PairedHost.fromJson(host.toJson()))
    }
}
