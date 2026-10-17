package com.ferrex.android.core.auth.enrollment

import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.nio.file.Files
import java.io.File

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class FileEnrollmentStoreTest {
    @Test fun journalSurvivesStoreRecreationWithoutSecretsAndClearsDurably() {
        val dir = Files.createTempDirectory("enrollment").toFile()
        try {
            val file = File(dir, "auth/receipt.json")
            val receipt = EnrollmentRecovery(EnrollmentOwner("origin", "server", "user", "session", "device", "local", "login", "key-digest"), "challenge", "verify_existing", "ABCD1234")
            FileEnrollmentStore(file).write(receipt)
            assertEquals(receipt, FileEnrollmentStore(file).read())
            val text = file.readText()
            for (secret in listOf("password", "pin", "proof", "signature", "nonce", "salt", "bearer")) assertFalse(text.contains("\"$secret\""))
            FileEnrollmentStore(file).clear(); assertNull(FileEnrollmentStore(file).read())
        } finally { dir.deleteRecursively() }
    }
}
