package com.ferrex.android.core.remote

import java.nio.file.Files
import org.junit.Test

class RemoteWireGoldenFixtureTest {
    @Test
    fun sharedRustWireFixturesDecodeInKotlin() {
        val directory = Files.createTempDirectory("ferrex-remote-golden").toFile()
        try {
            for (name in listOf("client-v1", "receipts-v1", "server-v1", "unknown-fields", "invalid-variants", "play-session-v1")) {
                val bytes = requireNotNull(javaClass.classLoader?.getResourceAsStream("remote/$name.json")).use { it.readBytes() }
                directory.resolve("$name.json").writeBytes(bytes)
            }
            com.ferrex.remote.fixture.main(arrayOf(directory.absolutePath))
        } finally {
            directory.deleteRecursively()
        }
    }
}
