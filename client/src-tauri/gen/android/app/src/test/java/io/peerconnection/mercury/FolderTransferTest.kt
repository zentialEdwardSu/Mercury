package io.peerconnection.mercury

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class FolderTransferTest {
    @Test
    fun preservesNestedFilesAndEmptyFolders() {
        assertEquals(listOf("旅行", "空目录"), FolderPaths.parts("旅行/空目录/", true))
        assertEquals(listOf("旅行", "一", "2.txt"), FolderPaths.parts("旅行/一/2.txt", false))
        assertEquals(listOf("空目录"), FolderPaths.parts("空目录/", true))
    }

    @Test
    fun rejectsEscapesConfusablesAndUnexpectedItemTypes() {
        for (name in listOf("../file", "root/../file", "root/C:/1", "/root/file", "root//file",
            "root/..", "root/／file", "root/CON.txt", "root/a\\b", "root/test.", "root/a\u202Eb",
            "root/\u0000", "root/a/", "top-level", "a/Ｂ：", "root/ .hidden")) {
            assertTrue(name, runCatching { FolderPaths.parts(name, false) }.isFailure)
        }
        assertTrue(runCatching { FolderPaths.parts("root/dir", true) }.isFailure)
    }

    @Test
    fun enforcesUtf8BytesDepthAndTotalPath() {
        val maxName = "旅".repeat(60)
        assertEquals(maxName, FolderPaths.segment(maxName))
        assertTrue(runCatching { FolderPaths.segment(maxName + "a") }.isFailure)
        assertEquals(32, FolderPaths.parts("a/".repeat(31) + "a", false).size)
        assertTrue(runCatching { FolderPaths.parts("a/".repeat(33), true) }.isFailure)
        assertTrue(runCatching { FolderPaths.parts((maxName + "/").repeat(12), true) }.isFailure)
    }

    @Test
    fun collisionNamesStayInsideTheUtf8Budget() {
        assertEquals("旅行 (2)", FolderPaths.uniqueRoot("旅行", setOf("旅行", "旅行 (1)")))
        assertEquals("Album (1)", FolderPaths.uniqueRoot("Album", setOf("album")))
        val original = "旅".repeat(60)
        val result = FolderPaths.uniqueRoot(original, setOf(original))
        assertTrue(result.toByteArray().size <= 180 && result.endsWith(" (1)"))
    }
}
