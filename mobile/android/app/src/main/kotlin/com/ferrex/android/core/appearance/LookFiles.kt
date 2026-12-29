package com.ferrex.android.core.appearance

import android.content.Context
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.nio.file.Files
import java.nio.file.StandardCopyOption

/**
 * What the device keeps of the looks. Every account has a folder with `look.json` and the picture named in it,
 * and `last` names the account that was in use last. Whatever cannot be read counts as not there.
 */
internal class LookFiles(private val root: File, private val outdated: List<File> = emptyList()) {
    fun last(): String? = read(File(root, LAST))?.decodeToString()?.takeIf(Account::matches)

    @Throws(IOException::class)
    fun use(account: String) = write(File(root, LAST), account.encodeToByteArray())

    fun look(account: String): AccountLook? = read(File(folder(account), LOOK))?.decodeToString()?.let(AccountLook::kept)

    fun picture(account: String, name: String): ByteArray? = read(File(folder(account), name + PICTURE))

    /** Keeps [look], with the [bytes] of its picture unless they are here already. An earlier picture goes. */
    @Throws(IOException::class)
    fun keep(account: String, look: AccountLook, bytes: ByteArray? = null) {
        val folder = folder(account)
        val picture = look.picture?.let { it + PICTURE }
        if (picture != null && bytes != null) write(File(folder, picture), bytes)
        write(File(folder, LOOK), look.written().encodeToByteArray())
        folder.listFiles()?.filter { it.name != LOOK && it.name != picture }?.forEach { it.delete() }
    }

    fun deleteOutdated() = outdated.forEach { it.deleteRecursively() }

    private fun folder(account: String) = File(root, account)

    private fun read(file: File): ByteArray? = try {
        file.takeIf { it.isFile }?.readBytes()
    } catch (_: IOException) {
        null
    }

    /** All of [bytes] under this name, or what was there before. */
    private fun write(file: File, bytes: ByteArray) {
        file.parentFile?.mkdirs()
        val next = File(file.path + ".next")
        try {
            FileOutputStream(next).use {
                it.write(bytes)
                it.fd.sync()
            }
            Files.move(next.toPath(), file.toPath(), StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
        } finally {
            // On a full disk, half of a file would take up the last room.
            next.delete()
        }
    }

    companion object {
        private const val LAST = "last"
        private const val LOOK = "look.json"
        private const val PICTURE = ".picture"
        private val Account = Regex("[0-9a-f]{64}")

        fun android(context: Context) = LookFiles(
            File(context.noBackupFilesDir, "look"),
            // Earlier versions drew their background on the device and kept it there.
            outdated = listOf(
                File(context.noBackupFilesDir, "appearance"),
                File(context.cacheDir, "selected-background-qa-state.json"),
                File(context.cacheDir, "selected-background-qa-state.json.next"),
            ),
        )
    }
}
