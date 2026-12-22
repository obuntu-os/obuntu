package dev.obuntu.companion

import dev.obuntu.companion.crypto.ObuntuCrypto
import dev.obuntu.companion.crypto.RecordBox
import dev.obuntu.companion.crypto.ViewHandshake
import dev.obuntu.companion.screen.Composer
import dev.obuntu.companion.screen.Viewport
import dev.obuntu.companion.screen.parameterSets
import org.json.JSONObject
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Test
import java.io.File

class ScreenViewTest {
    private fun hex(s: String) = ByteArray(s.length / 2) { s.substring(it * 2, it * 2 + 2).toInt(16).toByte() }
    private val vectors = JSONObject(listOf("../../test-vectors.json", "../test-vectors.json", "test-vectors.json").map(::File).first { it.isFile }.readText())

    @Test
    fun keysAndRecordsMatchTheComputers() {
        val v = vectors.getJSONObject("screen_view")
        val pq = vectors.getJSONObject("post_quantum_password")
        val session = v.getString("session")
        val computer = ObuntuCrypto.unb64u(v.getString("computer_ec_public_b64u"))
        val transcript = ObuntuCrypto.unb64u(v.getString("phone_ec_public_b64u")) + ObuntuCrypto.unb64u(pq.getString("mlkem768_public_b64u")) +
            computer + ObuntuCrypto.unb64u(pq.getString("mlkem_ct_b64u"))
        val keys = ViewHandshake.keys(
            ObuntuCrypto.privateKeyFromScalar(v.getString("phone_ec_private_scalar_hex")), computer, hex(pq.getString("mlkem_shared_hex")), transcript, session
        )
        assertEquals(v.getString("video_key_hex"), ObuntuCrypto.hexLower(keys.video))
        assertEquals(v.getString("input_key_hex"), ObuntuCrypto.hexLower(keys.input))

        val box = RecordBox(keys.video, session)
        val records = v.getJSONArray("video_records_b64u")
        val first = ObuntuCrypto.unb64u(records.getString(0))
        val second = ObuntuCrypto.unb64u(records.getString(1))
        assertEquals("\u0000{\"w\":1280,\"h\":800}", String(box.open(first.copyOfRange(4, first.size))))
        assertArrayEquals(byteArrayOf(1, 0, 0, 0, 1, 0x67), box.open(second.copyOfRange(4, second.size)))
        assertEquals(v.getString("input_record_b64u"), ObuntuCrypto.b64u(RecordBox(keys.input, session).seal(0, "{\"t\":\"click\",\"x\":0.5,\"y\":0.25}".toByteArray())))
        // Out of order: refused
        assertThrows(java.security.GeneralSecurityException::class.java) { RecordBox(keys.video, session).open(second.copyOfRange(4, second.size)) }
    }

    @Test
    fun aRealHandshakeAgrees() {
        val phone = ViewHandshake.create()
        assertEquals(ObuntuCrypto.MLKEM768_PUB_LEN, phone.kemPublic.size)
        val (ct, shared) = ObuntuCrypto.mlkemEncapsulate(phone.kemPublic)
        val computer = ObuntuCrypto.generateEphemeralP256()
        val pub = ObuntuCrypto.pubRaw(computer.public)
        val theirs = ViewHandshake.keys(computer.private, phone.ecPublic, shared, phone.ecPublic + phone.kemPublic + pub + ct, "s1")
        val mine = phone.finish(pub, ct, "s1")
        assertArrayEquals(theirs.video, mine.video)
        assertArrayEquals(theirs.input, mine.input)
    }

    @Test
    fun touchesLandOnTheRightPoint() {
        // A 16:10 screen in a tall phone: black above and below
        val v = Viewport(boxW = 1000f, boxH = 2000f, picW = 1600, picH = 1000)
        assertEquals(Pair(0.5f, 0.5f), v.pointAt(500f, 1000f))
        assertNull(v.pointAt(500f, 100f))
        assertEquals(Pair(0.5f, 0f), v.nearest(500f, 100f))
        // Pinching keeps what is between the fingers there
        val before = v.pointAt(700f, 1050f)!!
        val z = v.pinch(700f, 1050f, 4f, 0f, 0f)
        val after = z.pointAt(700f, 1050f)!!
        assertEquals(before.first, after.first, 0.001f)
        assertEquals(before.second, after.second, 0.001f)
        // It can't be pushed off the phone, and zooming out again puts it back in the middle
        val pushed = z.pinch(0f, 0f, 1f, 99999f, 0f)
        assertEquals(0f, pushed.pointAt(0f, 1000f)!!.first, 0.001f)
        assertEquals(0f, z.pinch(0f, 0f, 0.01f, 0f, 0f).dx, 0f)
    }

    @Test
    fun theKeyboardDoesNotShrinkThePicture() {
        val v = Viewport(picW = 1600, picH = 1000).resized(2000f, 1000f, 1000f, keyboard = false, lookAt = 0.5f)
        val typing = v.resized(2000f, 300f, 1000f, keyboard = true, lookAt = 0.8f)
        assertEquals(v.width, typing.width, 0f)
        assertEquals(0.8f, typing.pointAt(1000f, 150f)!!.second, 0.001f)      // what was tapped is in view
        assertEquals(v, typing.resized(2000f, 1000f, 1000f, keyboard = false, lookAt = 0.8f))
    }

    @Test
    fun keyboardCorrectionsBecomeBackspaces() {
        val out = StringBuilder()
        val c = Composer({ out.append(it) }, { n -> repeat(n) { out.append('<') } })
        c.compose("h"); c.compose("he"); c.compose("hel"); c.commit("hello ")
        assertEquals("hello ", out.toString())
        out.clear()
        c.compose("teh"); c.commit("the")
        assertEquals("teh<<he", out.toString())
        out.clear()
        c.compose("ok"); c.finish(); c.commit("!")
        assertEquals("ok!", out.toString())
    }

    @Test
    fun findsTheParameterSets() {
        val sps = byteArrayOf(0, 0, 0, 1, 0x67, 1, 2)
        val pps = byteArrayOf(0, 0, 0, 1, 0x68, 3)
        val idr = byteArrayOf(0, 0, 0, 1, 0x65, 9, 9)
        val (a, b) = parameterSets(sps + pps + idr)!!
        assertArrayEquals(sps, a)
        assertArrayEquals(pps, b)
        assertNull(parameterSets(idr))
    }
}
