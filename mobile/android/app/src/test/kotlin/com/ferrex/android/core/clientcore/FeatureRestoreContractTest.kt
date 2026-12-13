package com.ferrex.android.core.clientcore

import com.ferrex.connectivity.ContentId
import com.ferrex.connectivity.ContentKind
import com.ferrex.connectivity.FeatureGrant
import com.ferrex.connectivity.ReferenceRequestHandle
import com.ferrex.connectivity.ResponseException
import com.ferrex.presentation.core.Authority
import com.ferrex.presentation.core.FormFactor
import com.ferrex.presentation.core.ItemKey
import com.ferrex.presentation.core.ItemKind
import com.ferrex.presentation.core.NavEffect
import com.ferrex.presentation.core.NavEvent
import com.ferrex.presentation.core.NavResult
import com.ferrex.presentation.core.NavView
import com.ferrex.presentation.core.Now
import com.ferrex.presentation.core.RestoreState
import com.ferrex.presentation.core.Surface
import com.ferrex.presentation.ffi.NavigationHandle
import com.ferrex.presentation.ffi.navigationSlot
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

/** A phone reopens actual navigation bytes with client-core's authorized reference answer. */
class FeatureRestoreContractTest {
    private fun id(n: Int) = "00000000-0000-4000-8000-" + n.toString(16).padStart(12, '0')
    private val grant = FeatureGrant(id(0xacc), id(0x5e), 7, 11, listOf(id(0xa1), id(0xa2)))
    private val owner = Authority(grant.accountId, "https://ferrex.example", 2uL, 11uL)
    private val movie = ItemKey(ItemKind.MOVIE, id(0x110), null, id(0xa1))
    private val now = Now(10uL, 20L)
    private val answer = ClientCoreCorpus.fixture("movie_reference", "detail").bytes

    private fun persisted(): ByteArray = NavigationHandle(FormFactor.PHONE).use { phone ->
        var view: NavView? = null
        for (event in listOf(NavEvent.Bind(owner), NavEvent.Permitted(grant.permittedLibraries),
            NavEvent.Restored(navigationSlot(), byteArrayOf()))) {
            phone.step(event, now).view?.let { view = it }
        }
        val chosen = NavEvent.Open(requireNotNull(view).caller, Surface.Detail(movie), null, null, null)
        phone.step(chosen, now).effects.filterIsInstance<NavEffect.Persist>().single().bytes
    }

    private fun restore(phone: NavigationHandle, saved: ByteArray): NavEffect.ResolveRestore {
        val current = owner.copy(epoch = owner.epoch + 1uL)
        phone.step(NavEvent.Bind(current), now)
        phone.step(NavEvent.Permitted(grant.permittedLibraries), now)
        val candidate = phone.step(NavEvent.Restored(navigationSlot(), saved), now)
        assertEquals(Surface.Root, requireNotNull(candidate.view).top.surface)
        val read = candidate.effects.filterIsInstance<NavEffect.ResolveRestore>().single()
        assertEquals(current, read.authority)
        assertEquals(listOf(movie), read.items)
        return read
    }

    private fun result(read: NavEffect.ResolveRestore, bytes: ByteArray): NavEvent.Effect {
        val keys = read.items.map { ContentId(ContentKind.MOVIE, it.media) }
        val rows = ReferenceRequestHandle(grant, id(0xbeef), keys).use { it.decode(200u, null, bytes) }
        val missing = read.items.zip(rows).filter { (item, row) -> row.route?.libraryId != item.library }.map { it.first }
        return NavEvent.Effect(read.op, NavResult.Resolved(missing, emptyList()))
    }

    @Test fun onlyACompleteAuthorizedReadCanReopenTheSavedDetail() {
        val saved = persisted()
        NavigationHandle(FormFactor.PHONE).use { phone ->
            val first = restore(phone, saved)
            val reduced = grant.copy(permittedLibraries = listOf(id(0xa2)))
            val keys = first.items.map { ContentId(ContentKind.MOVIE, it.media) }
            ReferenceRequestHandle(reduced, id(0xbeef), keys).use { batch ->
                assertThrows(ResponseException.Forbidden::class.java) { batch.decode(200u, null, answer) }
            }
            val failed = phone.step(NavEvent.Effect(first.op, NavResult.Failed), now)
            assertEquals(RestoreState.FAILED, requireNotNull(failed.view).restore)
            val retry = phone.step(NavEvent.RetryRestore, now).effects.filterIsInstance<NavEffect.ResolveRestore>().single()
            assertTrue(retry.op != first.op)
            assertNull(phone.step(result(first, answer), now).view)
            val admitted = requireNotNull(phone.step(result(retry, answer), now).view)
            assertEquals(Surface.Detail(movie), admitted.top.surface)
            assertNull(admitted.playback)
        }
    }

    @Test fun deletedMediaAndAFormerOwnersReplyDoNotOpenAnything() {
        val saved = persisted()
        val envelope = Json.parseToJsonElement(answer.decodeToString()).jsonObject
        val data = envelope.getValue("data").jsonObject
        val row = data.getValue("items").jsonArray.single().jsonObject
        val absent = JsonObject(row + mapOf("library_id" to JsonNull, "reference" to JsonNull))
        val absentData = JsonObject(data + ("items" to JsonArray(listOf(absent))))
        val missing = JsonObject(envelope + ("data" to absentData)).toString().encodeToByteArray()
        NavigationHandle(FormFactor.PHONE).use { phone ->
            val read = restore(phone, saved)
            val view = requireNotNull(phone.step(result(read, missing), now).view)
            assertEquals(Surface.Root, view.top.surface)
            assertEquals(RestoreState.IDLE, view.restore)
        }
        for (next in listOf(owner.copy(account = id(0xace)), owner.copy(server = "https://other.example"))) {
            NavigationHandle(FormFactor.PHONE).use { phone ->
                val read = restore(phone, saved)
                val switched = requireNotNull(phone.step(NavEvent.Bind(next.copy(epoch = 4uL)), now).view)
                assertEquals(Surface.Root, switched.top.surface)
                assertNull(phone.step(result(read, answer), now).view)
            }
        }
    }
}
