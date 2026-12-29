package dev.obuntu.companion

import dev.obuntu.companion.model.AiFix
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AiFixTest {
    private fun fix(more: String) = AiFix.fromJson(JSONObject("""{"id":"a","stage":"plan","hash":"h","steps":[{"title":"T","undo":true}],"upstream":null$more}"""))

    @Test
    fun readsWhatTheComputerSays() {
        val f = fix("")
        assertEquals("T", f.steps.single().title)
        assertTrue(f.steps.single().undo && !f.steps.single().root)
        assertNull(f.upstream)
        assertFalse(f.working)
    }

    @Test
    fun keepsLookingWhileAChangeIsWrittenOrPosted() {
        for (s in listOf("getting", "writing", "posting")) assertTrue(AiFix.fromJson(JSONObject("""{"stage":"fixed","upstream":{"state":"$s","repo":"a/b"}}""")).working)
        val d = AiFix.fromJson(JSONObject("""{"stage":"fixed","checked":true,"upstream":{"state":"draft","files":["x","y"],"hash":"z"}}"""))
        assertFalse(d.working)
        assertEquals(2, d.upstream!!.files)
        assertTrue(d.says().contains("problem is gone"))
    }
}
