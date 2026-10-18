package com.ferrex.android.core.collections

import com.ferrex.android.core.home.HomeJsonBounds
import com.ferrex.android.core.library.ServerCacheScope
import kotlinx.serialization.*
import kotlinx.serialization.json.*
import java.io.ByteArrayOutputStream
import java.io.DataOutputStream
import java.nio.ByteBuffer
import java.nio.channels.FileChannel
import java.nio.charset.CodingErrorAction
import java.nio.file.*
import java.security.MessageDigest

private val collectionJournalJson = Json { encodeDefaults = true; explicitNulls = true }

@Serializable internal data class CollectionAuthoringResolution(
    val receipt: CollectionAuthoringReceipt? = null, val rejection: String? = null,
    val proposalReceipt: CollectionProposalCreationReceipt? = null,
) {
    fun validate(command: CollectionAuthoringCommand) {
        require(listOf(receipt, rejection, proposalReceipt).count { it != null } == 1)
        if (command.protocol == CollectionAuthoringProtocol.ProposalCreation) {
            require(receipt == null && rejection == null)
            command.proposalRequest.validateReceipt(requireNotNull(proposalReceipt))
            return
        }
        require(proposalReceipt == null)
        receipt?.let(command::validateReceipt)
        rejection?.let { require(it in setOf("collection_query_source_changed", "collection_revision_changed",
            "collection_edit_observation_changed", "collection_edit_version_changed")) }
    }
}
@Serializable internal data class CollectionAuthoringRecord(
    val version: Int = 1, val scope: CollectionAuthoringScope, val command: CollectionAuthoringCommand, val body_sha256: String,
    val resolution: CollectionAuthoringResolution? = null,
) {
    fun validate() {
        require(version == (if (command.protocol == CollectionAuthoringProtocol.ProposalCreation) 2 else 1) && scope.origin.length <= 2048)
        require(scope.origin == ServerCacheScope.canonicalizeServerUrl(scope.origin))
        authoringUuid(scope.account); authoringUuid(scope.server); command.validate(); resolution?.validate(command)
        if (command.protocol == CollectionAuthoringProtocol.ProposalCreation) {
            val authority = command.proposalRequest.authority
            require(authority.getValue("owner_id").jsonPrimitive.content == scope.account &&
                authority.getValue("server_id").jsonPrimitive.content == scope.server)
        }
        require(body_sha256 == bodyHash(command))
    }
    companion object {
        fun pending(scope: CollectionAuthoringScope, command: CollectionAuthoringCommand) =
            CollectionAuthoringRecord(version = if (command.protocol == CollectionAuthoringProtocol.ProposalCreation) 2 else 1,
                scope = scope, command = command, body_sha256 = bodyHash(command))
        private fun bodyHash(command: CollectionAuthoringCommand) = MessageDigest.getInstance("SHA-256")
            .digest(command.body.toByteArray(Charsets.UTF_8)).joinToString("") { "%02x".format(it) }
    }
}
internal interface CollectionAuthoringJournal {
    fun read(scope: CollectionAuthoringScope): CollectionAuthoringRecord?
    fun pending(record: CollectionAuthoringRecord)
    fun resolve(record: CollectionAuthoringRecord, resolution: CollectionAuthoringResolution)
}
internal open class CollectionAuthoringFileOps {
    open fun sync(path: Path) { FileChannel.open(path, StandardOpenOption.READ).use { it.force(true) } }
}
/** Android owns the base directory alias; links inside our journal remain invalid. */
internal fun collectionAuthoringRoot(noBackupDirectory: Path): Path =
    noBackupDirectory.toRealPath().resolve("ferrex/collection-authoring-pending/v1")

/** One account record; settled receipt may be replaced, unresolved bytes never are. No auto repair. */
internal class FileCollectionAuthoringJournal(
    rootProvider: () -> Path,
    private val files: CollectionAuthoringFileOps = CollectionAuthoringFileOps(),
) : CollectionAuthoringJournal {
    constructor(root: Path, files: CollectionAuthoringFileOps = CollectionAuthoringFileOps()) : this({ root }, files)
    private val root by lazy(rootProvider)
    private var poisoned = false
    private fun namespace(scope: CollectionAuthoringScope): String {
        val bytes = ByteArrayOutputStream()
        DataOutputStream(bytes).use { out -> listOf(scope.origin, scope.server, scope.account).forEach {
            val data = it.toByteArray(Charsets.UTF_8); out.writeInt(data.size); out.write(data)
        } }
        return MessageDigest.getInstance("SHA-256").digest(bytes.toByteArray()).joinToString("") { "%02x".format(it) }
    }
    private fun directory(path: Path) {
        require(!Files.isSymbolicLink(path) && Files.isDirectory(path, LinkOption.NOFOLLOW_LINKS)) {
            "Collection recovery requires a directory without a symbolic link: $path"
        }
    }
    private fun ancestors(path: Path) { path.parent?.let(::ancestors); if (Files.exists(path, LinkOption.NOFOLLOW_LINKS)) directory(path) }
    private fun inspect() {
        check(!poisoned) { "Collection storage durability is uncertain" }
        ancestors(root)
        if (!Files.exists(root, LinkOption.NOFOLLOW_LINKS)) return
        Files.newDirectoryStream(root).use { accounts ->
            var count = 0
            for (account in accounts) {
                require(++count <= 8 && account.fileName.toString().matches(Regex("[0-9a-f]{64}"))); directory(account)
                Files.newDirectoryStream(account).use { entries ->
                    var entriesCount = 0
                    for (entry in entries) {
                        require(++entriesCount <= 2 && entry.fileName.toString() in setOf("record.json", "record.tmp"))
                        require(!Files.isSymbolicLink(entry) && Files.isRegularFile(entry, LinkOption.NOFOLLOW_LINKS) && Files.size(entry) <= MAX_BYTES)
                    }
                }
            }
        }
    }
    override fun read(scope: CollectionAuthoringScope): CollectionAuthoringRecord? {
        inspect()
        val directory = root.resolve(namespace(scope))
        require(!Files.exists(directory.resolve("record.tmp"), LinkOption.NOFOLLOW_LINKS)) { "Incomplete collection storage; inspect recovery" }
        val file = directory.resolve("record.json")
        if (!Files.exists(file, LinkOption.NOFOLLOW_LINKS)) return null
        val bytes = Files.newInputStream(file).use { input ->
            val out = ByteArrayOutputStream(); val buffer = ByteArray(8192)
            while (true) { val count = input.read(buffer); if (count < 0) break; require(out.size() + count <= MAX_BYTES); out.write(buffer, 0, count) }
            out.toByteArray()
        }
        val text = Charsets.UTF_8.newDecoder().onMalformedInput(CodingErrorAction.REPORT)
            .onUnmappableCharacter(CodingErrorAction.REPORT).decode(ByteBuffer.wrap(bytes)).toString()
        HomeJsonBounds.check(text, maxString = COLLECTION_PROPOSAL_MAX_BYTES, maxArray = 100_000)
        return collectionJournalJson.decodeFromString<CollectionAuthoringRecord>(text).also { it.validate(); require(it.scope == scope) }
    }
    private fun mkdir(path: Path) {
        if (Files.exists(path, LinkOption.NOFOLLOW_LINKS)) { directory(path); return }
        path.parent?.let(::mkdir); Files.createDirectory(path); path.parent?.let(files::sync)
    }
    private fun replace(record: CollectionAuthoringRecord) {
        record.validate(); inspect()
        val data = collectionJournalJson.encodeToString(record).toByteArray(Charsets.UTF_8)
        require(data.size <= MAX_BYTES)
        val directory = root.resolve(namespace(record.scope))
        try {
            mkdir(directory)
            val temporary = directory.resolve("record.tmp")
            FileChannel.open(temporary, StandardOpenOption.CREATE_NEW, StandardOpenOption.WRITE).use { channel ->
                val bytes = ByteBuffer.wrap(data); while (bytes.hasRemaining()) channel.write(bytes); channel.force(true)
            }
            Files.move(temporary, directory.resolve("record.json"), StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
            files.sync(directory)
        } catch (e: Exception) { poisoned = true; throw e }
    }
    override fun pending(record: CollectionAuthoringRecord) {
        require(record.resolution == null)
        val existing = read(record.scope)
        require(existing == null || existing.resolution != null) { "A collection operation is unresolved" }
        replace(record)
    }
    override fun resolve(record: CollectionAuthoringRecord, resolution: CollectionAuthoringResolution) {
        resolution.validate(record.command)
        val saved = requireNotNull(read(record.scope))
        require(saved.command == record.command && saved.resolution == null)
        replace(saved.copy(resolution = resolution))
    }
    // A full reviewed order and explicit Pins may each contain 100k work IDs. Resolution stores
    // the exact original body plus its equally bounded receipt; never trim either to fit v1 limits.
    companion object { private const val MAX_BYTES = 4 * COLLECTION_PROPOSAL_MAX_BYTES }
}
