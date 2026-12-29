package dev.obuntu.companion.model

import org.json.JSONObject

/** One step the AI wants to take, as the computer checked it. */
data class AiFixStep(val title: String, val why: String, val command: String, val note: String, val root: Boolean, val undo: Boolean)

/** A change for the project whose code is at fault. state: getting, writing, nothing, failed, draft, posting, posted. */
data class AiUpstream(val state: String, val repo: String, val error: String, val title: String, val body: String, val patch: String, val files: Int, val hash: String, val url: String)

/**
 * Let AI fix it, as the computer tells it (lib/obuntu/ai/fixer.py). stage: planning, plan, advice, applying, checking, ask, fixed,
 * not_fixed, undoing, undone, failed, broken.
 */
data class AiFix(
    val id: String, val stage: String, val cause: String, val advice: String, val error: String, val steps: List<AiFixStep>, val hash: String,
    val canRetry: Boolean, val canUndo: Boolean, val checked: Boolean, val canUpstream: Boolean, val upstream: AiUpstream?
) {
    val working: Boolean get() = stage in setOf("planning", "applying", "checking", "undoing") || upstream?.state in setOf("getting", "writing", "posting")

    /** What is going on, or how it went, in a few words. */
    fun says(): String = when {
        upstream?.state == "getting" -> "Downloading the source of ${upstream.repo}…"
        upstream?.state == "writing" -> "AI is writing a change for ${upstream.repo}. You can close this; it goes on."
        upstream?.state == "posting" -> "Opening the pull request…"
        else -> when (stage) {
            "planning" -> "Looking for a fix. This can take a few minutes; you can close this."
            "applying" -> "Making the change…"
            "checking" -> "Checking whether the problem is gone…"
            "undoing" -> "Putting it back…"
            "ask" -> "The change is made. The computer can't tell by itself: is the problem gone?"
            "fixed" -> if (checked) "Fixed. The computer checked: the problem is gone." else "Fixed."
            "not_fixed" -> "That did not fix it."
            "undone" -> "Put back as it was."
            else -> ""
        }
    }

    companion object {
        fun fromJson(o: JSONObject): AiFix = AiFix(
            o.optString("id"), o.optString("stage"), o.optString("cause"), o.optString("advice"), o.optString("error"),
            o.optJSONArray("steps").mapObjects { AiFixStep(it.optString("title"), it.optString("why"), it.optString("command"), it.optString("note"), it.optBoolean("root"), it.optBoolean("undo")) },
            o.optString("hash"), o.optBoolean("can_retry"), o.optBoolean("can_undo"), o.optBoolean("checked"), o.optBoolean("can_upstream"),
            o.optJSONObject("upstream")?.let {
                AiUpstream(it.optString("state"), it.optString("repo"), it.optString("error"), it.optString("title"), it.optString("body"), it.optString("patch"),
                    it.optJSONArray("files")?.length() ?: 0, it.optString("hash"), it.optString("url"))
            }
        )
    }
}
