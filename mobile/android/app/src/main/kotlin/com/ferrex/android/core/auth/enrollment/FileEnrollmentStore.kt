package com.ferrex.android.core.auth.enrollment

import android.util.AtomicFile
import kotlinx.serialization.json.Json
import kotlinx.serialization.encodeToString
import java.io.File

internal class FileEnrollmentStore(file: File) : EnrollmentStore {
    private val atomic = AtomicFile(file)
    @Synchronized override fun read(): EnrollmentRecovery? {
        if (!atomic.baseFile.exists() && !File(atomic.baseFile.path + ".bak").exists()) return null
        val bytes = atomic.openRead().use { input ->
            val output = java.io.ByteArrayOutputStream()
            val chunk = ByteArray(1024)
            while (true) {
                val count = input.read(chunk)
                if (count < 0) break
                require(output.size() + count <= 8192) { "Enrollment recovery exceeds its size limit" }
                output.write(chunk, 0, count)
            }
            output.toByteArray()
        }
        return Json.decodeFromString<EnrollmentRecovery>(bytes.toString(Charsets.UTF_8))
    }
    @Synchronized override fun write(value: EnrollmentRecovery) {
        atomic.baseFile.parentFile?.mkdirs()
        val stream = atomic.startWrite()
        try { stream.write(Json.encodeToString(value).toByteArray()); atomic.finishWrite(stream) }
        catch (failure: Exception) { atomic.failWrite(stream); throw failure }
    }
    @Synchronized override fun clear() {
        atomic.delete()
        check(!atomic.baseFile.exists() && !File(atomic.baseFile.path + ".bak").exists())
    }
}
