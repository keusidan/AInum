package ai.arce.app.linux

import java.io.File
import java.nio.file.Files
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

/** The proot command lines [LinuxEnv] builds, on a plain JVM (no device, no proot is started). */
class LinuxEnvCommandTest {
    private lateinit var root: File
    private lateinit var libs: File
    private lateinit var env: LinuxEnv

    @Before
    fun setUp() {
        root = Files.createTempDirectory("linux-env-test").toFile()
        libs = File(root, "lib").apply { mkdirs() }
        File(libs, "libproot.so").writeText("proot")
        File(libs, "libproot_loader.so").writeText("loader")
        env = LinuxEnv(prootLibraryDir = libs, baseDir = File(root, "files"), tmpDir = File(root, "cache"))
    }

    @After
    fun tearDown() {
        root.deleteRecursively()
    }

    private fun bindings(line: List<String>): List<String> =
        line.indices.filter { line[it] == "-b" }.map { line[it + 1] }

    @Test
    fun aBuildWithoutTheCliBindsOnlyTheSystemFolders() {
        val line = env.prootCommand("ls", "/workspace")
        assertEquals(listOf("/dev", "/proc", "${env.workspace.path}:/workspace"), bindings(line))
        assertFalse(line.any { it.contains("/usr/local/bin/") })
        assertFalse(line.contains("AINUM_BUNDLED=android"))
        assertEquals(false, env.status(0)["cliPresent"])
    }

    @Test
    fun theBundledCliIsOnThePathAsAinumAndArce() {
        val cli = File(libs, "libainum.so").apply { writeText("cli") }
        val line = env.prootCommand("ainum --version", "/workspace")
        assertEquals(
            listOf(
                "/dev",
                "/proc",
                "${env.workspace.path}:/workspace",
                "${cli.path}:/usr/local/bin/ainum",
                "${cli.path}:/usr/local/bin/arce",
            ),
            bindings(line),
        )
        // proot's own options come before the program it starts (`env -i ...`)
        assertTrue(line.indexOf("${cli.path}:/usr/local/bin/arce") < line.indexOf("/usr/bin/env"))
        assertTrue(line.contains("PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"))
        assertTrue(line.indexOf("AINUM_BUNDLED=android") > line.indexOf("/usr/bin/env"))
        assertEquals(listOf("/bin/bash", "-c", "ainum --version"), line.takeLast(3))
        assertEquals(true, env.status(0)["cliPresent"])
    }

    @Test
    fun sessionsSeeTheCliToo() {
        val cli = File(libs, "libainum.so").apply { writeText("cli") }
        val line = env.sessionCommand("bash", "/workspace", emptyMap(), 80, 24)
        assertTrue(bindings(line).contains("${cli.path}:/usr/local/bin/ainum"))
        assertTrue(bindings(line).contains("${cli.path}:/usr/local/bin/arce"))
        assertEquals("stty cols 80 rows 24 2>/dev/null; bash", line.last())
    }

    @Test
    fun aFolderNamedLikeTheCliIsNotTakenForIt() {
        File(libs, "libainum.so").mkdirs()
        assertFalse(env.prootCommand("ls", "/").any { it.contains("/usr/local/bin/") })
    }

    @Test
    fun secretsFollowTheClearedEnvironment() {
        val line = env.sessionCommand("bash", "/workspace", mapOf("ARCE_SECRET_OPENAI" to "sk-test-123"), 80, 24)
        val clear = line.indexOf("-i")
        assertEquals("/usr/bin/env", line[clear - 1])
        assertTrue(line.indexOf("ARCE_SECRET_OPENAI=sk-test-123") > clear)
    }

    @Test
    fun providerKeyNamesAreUsableSecretNames() {
        assertTrue(LinuxEnv.validSecretName("ARCE_SECRET_OPENAI"))
        assertTrue(LinuxEnv.validSecretName("ARCE_SECRET_OPEN_ROUTER_KEY"))
        assertFalse(LinuxEnv.validSecretName("PATH"))
        assertFalse(LinuxEnv.validSecretName("ARCE-SECRET"))
        assertFalse(LinuxEnv.validSecretName("A".repeat(65)))
    }
}
