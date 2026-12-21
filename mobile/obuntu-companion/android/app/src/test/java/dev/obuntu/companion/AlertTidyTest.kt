package dev.obuntu.companion

import dev.obuntu.companion.model.DesktopNotification
import dev.obuntu.companion.security.CompanionStateHolder
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/** Swipe left deletes, swipe right archives, Clear all clears, and the last of them can be undone. */
class AlertTidyTest {
    private fun n(id: Int) = DesktopNotification(id, "Obuntu", "Alert $id", "", 1, false)
    private fun shown() = CompanionStateHolder.notifications.value.map { it.id }
    private fun archived() = CompanionStateHolder.archived.value.map { it.id }

    @Before
    fun reset() {
        CompanionStateHolder.restoreCleared(CompanionStateHolder.Cleared())
        CompanionStateHolder.setNotifications(listOf(n(1), n(2), n(3)))
    }

    @Test
    fun deleteAndUndo() {
        CompanionStateHolder.delete(2)
        assertEquals(listOf(1, 3), shown())
        assertTrue(CompanionStateHolder.undo())
        assertEquals(listOf(1, 2, 3), shown())
        assertFalse("only one step of undo", CompanionStateHolder.undo())
    }

    @Test
    fun archiveKeepsItOutOfTheWayAndCanComeBack() {
        CompanionStateHolder.archive(1)
        assertEquals(listOf(2, 3), shown())
        assertEquals(listOf(1), archived())
        CompanionStateHolder.clearAll()                       // Clear all leaves archived alerts alone
        assertEquals(emptyList<Int>(), shown())
        assertEquals(listOf(1), archived())
        CompanionStateHolder.unarchive(1)
        assertEquals(emptyList<Int>(), archived())
        assertEquals("cleared by Clear all already", emptyList<Int>(), shown())
        CompanionStateHolder.undo()
        assertEquals(listOf(1), archived())
    }

    @Test
    fun clearAllUndoAndNewAlertsStillArrive() {
        CompanionStateHolder.clearAll()
        assertEquals(emptyList<Int>(), shown())
        CompanionStateHolder.setNotifications(listOf(n(1), n(2), n(3), n(4)))
        assertEquals(listOf(4), shown())
        CompanionStateHolder.undo()
        assertEquals(listOf(1, 2, 3, 4), shown())
    }

    @Test
    fun deleteAllArchivedAndStateSurvivesARestart() {
        CompanionStateHolder.archive(2)
        CompanionStateHolder.archive(3)
        CompanionStateHolder.deleteAllArchived()
        assertEquals(emptyList<Int>(), archived())
        val saved = CompanionStateHolder.clearedState()
        CompanionStateHolder.restoreCleared(CompanionStateHolder.Cleared())
        CompanionStateHolder.restoreCleared(saved)
        assertEquals(listOf(1), shown())
        assertFalse("a restart starts without an undo step", CompanionStateHolder.undo())
    }
}
