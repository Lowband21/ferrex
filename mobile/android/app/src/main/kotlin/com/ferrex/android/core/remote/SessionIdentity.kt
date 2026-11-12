package com.ferrex.android.core.remote

import java.nio.ByteBuffer
import java.security.MessageDigest
import java.util.UUID

/** The existing hub Play-Now UUIDv5 derivation, checked by shared golden traces. */
private fun uuidBytes(id: UUID)=ByteBuffer.allocate(16).putLong(id.mostSignificantBits).putLong(id.leastSignificantBits).array()
private fun uuidV5(namespace: UUID,name: ByteArray): UUID {
    val digest=MessageDigest.getInstance("SHA-1")
    digest.update(uuidBytes(namespace))
    val result=digest.digest(name).copyOf(16)
    result[6]=((result[6].toInt() and 0x0f) or 0x50).toByte()
    result[8]=((result[8].toInt() and 0x3f) or 0x80).toByte()
    val buffer=ByteBuffer.wrap(result)
    return UUID(buffer.long,buffer.long)
}
internal fun assignedPlaySession(controller: DeviceKey,intent: Id): Id {
    val namespace=uuidV5(UUID.fromString(controller.client_device_id.value),uuidBytes(UUID.fromString(intent.value)))
    return Id(uuidV5(UUID.fromString(controller.account_id.value),uuidBytes(namespace)).toString())
}
/** The existing hub phase UUID; this derives no new identity or ordering value. */
internal fun assignedCommandId(boot: Id,intent: IntentKey,label: String): Id {
    val natural=UUID.fromString(assignedPlaySession(intent.controller,intent.id).value)
    val namespace=uuidV5(UUID.fromString(boot.value),uuidBytes(natural))
    return Id(uuidV5(namespace,label.toByteArray(Charsets.UTF_8)).toString())
}
