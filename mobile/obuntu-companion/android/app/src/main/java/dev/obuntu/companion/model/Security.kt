package dev.obuntu.companion.model

import org.json.JSONArray
import org.json.JSONObject

internal fun <T> JSONArray?.mapObjects(f: (JSONObject) -> T): List<T> =
    if (this == null) emptyList() else (0 until length()).mapNotNull { optJSONObject(it) }.map(f)

private fun JSONArray?.strings(): List<String> =
    if (this == null) emptyList() else (0 until length()).map { optString(it) }.filter { it.isNotBlank() }

/** What a fix changes, in sentences, and the commands for those who want them. */
data class FindingFix(val changes: List<String>, val commands: List<String>)

/** One check. state: ok, info (a note), auto (the computer is handling it), action (needs you). */
data class Finding(
    val id: String, val title: String, val state: String, val text: String, val why: String, val detail: String, val fix: FindingFix?
) {
    val needsYou: Boolean get() = state == "action"
}

data class SecurityArea(val id: String, val title: String, val state: String, val summary: String, val findings: List<Finding>)

data class SecurityReport(
    val headline: String, val subline: String, val state: String, val actions: Int, val restart: Boolean, val nextUpdate: String,
    val checked: Long, val areas: List<SecurityArea>, val canFix: Boolean, val fixingId: String, val fixingState: String
) {
    val needsYou: List<Finding> get() = areas.flatMap { it.findings }.filter { it.needsYou }

    companion object {
        fun fromJson(o: JSONObject): SecurityReport = SecurityReport(
            headline = o.optString("headline"), subline = o.optString("subline"), state = o.optString("state", "ok"),
            actions = o.optInt("actions"), restart = o.optBoolean("restart"), nextUpdate = o.optString("next_update"),
            checked = o.optLong("checked"), canFix = o.optBoolean("can_fix"),
            fixingId = o.optJSONObject("fixing")?.optString("id").orEmpty(),
            fixingState = o.optJSONObject("fixing")?.optString("state").orEmpty(),
            areas = o.optJSONArray("areas").mapObjects { a ->
                SecurityArea(a.optString("id"), a.optString("title"), a.optString("state", "ok"), a.optString("summary"),
                    a.optJSONArray("findings").mapObjects { f ->
                        Finding(f.optString("id"), f.optString("title"), f.optString("state", "info"), f.optString("text"),
                            f.optString("why"), f.optString("detail"),
                            f.optJSONObject("fix")?.let { FindingFix(it.optJSONArray("changes").strings(), it.optJSONArray("commands").strings()) })
                    })
            })
    }
}

/** What Ask AI would send, exactly, and where it would go. Nothing is sent until the person taps Ask. */
data class AskPreview(val id: String, val title: String, val text: String, val ready: Boolean, val local: Boolean, val note: String) {
    companion object {
        fun fromJson(o: JSONObject) = AskPreview(o.optString("ask"), o.optString("title"), o.optString("text"),
            o.optBoolean("ready"), o.optBoolean("local"), o.optString("note"))
    }
}

/** state: thinking, done, failed. */
data class AskAnswer(val id: String, val title: String, val state: String, val text: String, val canFix: Boolean = false, val fixId: String = "") {
    companion object {
        fun listFrom(a: JSONArray?): List<AskAnswer> =
            a.mapObjects { AskAnswer(it.optString("id"), it.optString("title"), it.optString("state"), it.optString("text"),
                it.optBoolean("can_fix"), it.optString("fix_id")) }
    }
}
