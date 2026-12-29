package com.ferrex.android.core.appearance

import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.ImageBitmapConfig
import androidx.compose.ui.graphics.colorspace.ColorSpaces
import com.ferrex.android.ui.theme.Look
import com.ferrex.android.ui.theme.LookColors
import com.ferrex.android.ui.theme.SampleLook
import java.io.File
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

@OptIn(ExperimentalCoroutinesApi::class)
class LookKeeperTest {
    @get:Rule val folder = TemporaryFolder()
    private val root by lazy { File(folder.root, "look") }
    private val files by lazy { LookFiles(root) }

    private val anna = LookSession("https://home.invalid", "anna", "first", confirmed = true)
    private val ben = LookSession("https://home.invalid", "ben", "second", confirmed = true)
    private val lights = "1".repeat(32)
    private val waves = "2".repeat(32)
    private val violet = AccountLook(SampleLook.Violet.named, lights)
    private val warm = AccountLook(SampleLook.Warm.named, waves)

    @After
    fun usualLook() {
        Look.colors = LookColors.Shipped
        Look.picture = null
    }

    /** The app on somebody's phone, and the server it talks to. Seconds are those since the test began. */
    private inner class Phone(private val test: TestScope) : LookTransport {
        val sessions = MutableStateFlow<LookSession?>(null)
        val credential = MutableStateFlow(1L)
        val keeper = LookKeeper(files, { bytes -> bytes.decodeToString().takeIf { it != "noise" }?.let(::Picture) },
            test.backgroundScope, StandardTestDispatcher(test.testScheduler))

        /** When it asked for the look, and for which pictures. */
        val asked = mutableListOf<Long>()
        val fetched = mutableListOf<String>()

        var look: suspend (LookSession) -> LookReply = { found(violet) }
        var picture: suspend (String) -> LookReply = { LookReply.Found(it.encodeToByteArray()) }

        override suspend fun get(session: LookSession, path: String): LookReply {
            val name = path.removePrefix("/api/v1/users/me/look")
            if (name.isNotEmpty()) return picture(name.removePrefix("/pictures/").also { fetched += it })
            asked += test.testScheduler.currentTime / 1000
            return look(session)
        }

        fun start() {
            keeper.start()
            test.backgroundScope.launch { keeper.follow(sessions, this@Phone, credential) }
            test.runCurrent()
        }

        fun signIn(session: LookSession?) {
            sessions.value = session
            test.runCurrent()
        }

        fun inFront(now: Boolean) {
            keeper.inFront(now)
            test.runCurrent()
        }

        fun wait(seconds: Int) {
            test.advanceTimeBy(seconds * 1000L)
            test.runCurrent()
        }

        fun open(session: LookSession) {
            start()
            inFront(true)
            signIn(session)
        }
    }

    private class Picture(val name: String) : ImageBitmap {
        override val width = 3
        override val height = 2
        override val colorSpace = ColorSpaces.Srgb
        override val hasAlpha = false
        override val config = ImageBitmapConfig.Argb8888
        override fun readPixels(buffer: IntArray, startX: Int, startY: Int, width: Int, height: Int, bufferOffset: Int, stride: Int) = Unit
        override fun prepareToDraw() = Unit
    }

    private fun found(look: AccountLook) = LookReply.Found("""{"status":"success","data":${look.written()}}""".encodeToByteArray())

    private fun assertShows(look: SampleLook, picture: String?) {
        assertEquals(look, SampleLook.entries.singleOrNull { it.colors == Look.colors })
        assertEquals(picture, (Look.picture as Picture?)?.name)
    }

    @Test
    fun theServerIsAskedWhileSomebodyIsSignedInAndTheAppIsInFront() = runTest {
        val phone = Phone(this)
        phone.start()
        phone.inFront(true)
        phone.wait(60)
        phone.signIn(anna.copy(confirmed = false))
        phone.wait(60)
        assertEquals("nobody whom the server has let in", emptyList<Long>(), phone.asked)

        phone.signIn(anna)
        assertShows(SampleLook.Violet, lights)
        phone.wait(31)
        assertEquals(listOf(120L, 135L, 150L), phone.asked)

        phone.inFront(false)
        phone.wait(600)
        assertEquals("not in front", 3, phone.asked.size)
        phone.inFront(true)
        assertEquals("at once when it is back", listOf(751L), phone.asked.drop(3))
        phone.wait(15)
        assertEquals(766L, phone.asked.last())

        phone.signIn(null)
        phone.wait(600)
        assertEquals("signed out", 5, phone.asked.size)
        assertShows(SampleLook.Violet, lights)
    }

    @Test
    fun afterFailuresItAsksLessAndLessOften() = runTest {
        val phone = Phone(this)
        phone.look = { LookReply.Failed }
        phone.open(anna)
        phone.wait(800)
        // An answer that is no look is a failure too.
        phone.look = { LookReply.Found("<html>".encodeToByteArray()) }
        phone.wait(300)
        assertEquals(listOf(0L, 30L, 90L, 210L, 450L, 750L, 1050L), phone.asked)
        assertShows(SampleLook.Shipped, null)
        phone.look = { found(violet) }
        phone.wait(290)
        assertEquals("as often as before once it works again", listOf(1350L, 1365L, 1380L), phone.asked.drop(7))
        assertShows(SampleLook.Violet, lights)
    }

    @Test
    fun aRenewedSessionIsAskedWithAtOnce() = runTest {
        val phone = Phone(this)
        phone.look = { LookReply.Failed }
        phone.open(anna)
        phone.wait(40)
        phone.look = { found(violet) }
        phone.credential.value = 2
        runCurrent()
        assertEquals(listOf(0L, 30L, 40L), phone.asked)
        assertShows(SampleLook.Violet, lights)
    }

    @Test
    fun aServerWithoutLooksIsAskedOncePerVisit() = runTest {
        files.keep(anna.account, violet, lights.encodeToByteArray())
        val phone = Phone(this)
        phone.look = { LookReply.Missing }
        phone.open(anna)
        phone.wait(600)
        phone.signIn(anna.copy(confirmed = false))
        phone.signIn(anna)
        assertEquals(listOf(0L), phone.asked)
        phone.inFront(false)
        phone.inFront(true)
        phone.wait(600)
        assertEquals(listOf(0L, 600L), phone.asked)
        assertShows(SampleLook.Violet, lights)
    }

    @Test
    fun theLastLookIsThereBeforeAnythingIsDrawn() = runTest {
        files.keep(anna.account, violet, lights.encodeToByteArray())
        files.use(anna.account)
        val keeper = Phone(this).keeper
        keeper.start()
        assertShows(SampleLook.Violet, null)
        assertFalse(keeper.ready)
        runCurrent()
        assertShows(SampleLook.Violet, lights)
        assertTrue(keeper.ready)
    }

    @Test
    fun aDeviceWithoutALookNeedNotWait() = runTest {
        val keeper = Phone(this).keeper
        keeper.start()
        assertTrue(keeper.ready)
        assertShows(SampleLook.Shipped, null)
    }

    @Test
    fun garbageOnTheDeviceIsTheShippedLookUntilTheServerAnswers() = runTest {
        files.keep(anna.account, violet, "noise".encodeToByteArray())
        files.use(anna.account)
        val keeper = Phone(this).keeper
        keeper.start()
        runCurrent()
        assertTrue(keeper.ready)
        assertShows(SampleLook.Violet, null)

        File(root, "${anna.account}/look.json").writeText("\u0000")
        val phone = Phone(this)
        phone.start()
        assertShows(SampleLook.Shipped, null)
        phone.inFront(true)
        phone.signIn(anna)
        assertShows(SampleLook.Violet, lights)
    }

    @Test
    fun anotherAccountHasItsOwnLookAtOnceAndSigningOutChangesNothing() = runTest {
        files.keep(anna.account, violet, lights.encodeToByteArray())
        files.keep(ben.account, warm, waves.encodeToByteArray())
        files.use(anna.account)
        val phone = Phone(this)
        phone.look = { LookReply.Failed }
        phone.start()
        phone.signIn(ben.copy(confirmed = false))
        assertShows(SampleLook.Warm, waves)
        phone.signIn(null)
        assertShows(SampleLook.Warm, waves)
        assertEquals("the next start shows this one", ben.account, files.last())

        phone.signIn(LookSession("https://home.invalid", "clara", "third", confirmed = true))
        assertShows(SampleLook.Shipped, null)
        // The same name on another server is somebody else.
        phone.signIn(anna.copy(server = "https://office.invalid"))
        assertShows(SampleLook.Shipped, null)
        phone.signIn(anna)
        assertShows(SampleLook.Violet, lights)
    }

    @Test
    fun aLateAnswerIsNotForTheNextAccount() = runTest {
        val late = CompletableDeferred<LookReply>()
        val phone = Phone(this)
        phone.look = { if (it.user == "anna") late.await() else LookReply.Failed }
        phone.open(anna)
        phone.signIn(ben)
        late.complete(found(violet))
        phone.wait(1)
        assertShows(SampleLook.Shipped, null)
        assertNull(files.look(anna.account))
        assertNull(files.look(ben.account))
    }

    @Test
    fun aPictureIsFetchedWhenItsNameIsNewAndTheOldOneStaysMeanwhile() = runTest {
        val phone = Phone(this)
        phone.open(anna)
        phone.wait(30)
        assertEquals(listOf(0L, 15L, 30L), phone.asked)
        assertEquals(listOf(lights), phone.fetched)

        val onItsWay = CompletableDeferred<LookReply>()
        phone.look = { found(warm) }
        phone.picture = { onItsWay.await() }
        phone.wait(15)
        assertShows(SampleLook.Warm, lights)
        assertEquals("the device keeps what belongs together", warm.copy(picture = lights), files.look(anna.account))
        onItsWay.complete(LookReply.Found(waves.encodeToByteArray()))
        runCurrent()
        assertShows(SampleLook.Warm, waves)
        assertEquals(warm, files.look(anna.account))
        assertEquals(waves, files.picture(anna.account, waves)?.decodeToString())
        assertNull(files.picture(anna.account, lights))
        assertEquals(listOf(lights, waves), phone.fetched)
    }

    @Test
    fun aPictureThatDoesNotArriveLeavesTheOldOne() = runTest {
        val phone = Phone(this)
        phone.open(anna)
        phone.look = { found(warm) }
        for (reply in listOf(LookReply.Failed, LookReply.Found("noise".encodeToByteArray()))) {
            phone.picture = { reply }
            phone.wait(60)
            assertShows(SampleLook.Warm, lights)
        }
        phone.picture = { LookReply.Found(it.encodeToByteArray()) }
        phone.wait(300)
        assertShows(SampleLook.Warm, waves)
    }

    @Test
    fun whenAPictureIsGoneTheLookHasChangedAndIsAskedForAgain() = runTest {
        val phone = Phone(this)
        phone.look = { if (phone.asked.size == 1) found(violet) else found(warm) }
        phone.picture = { if (it == lights) LookReply.Missing else LookReply.Found(it.encodeToByteArray()) }
        phone.open(anna)
        assertEquals(listOf(0L, 0L), phone.asked)
        assertShows(SampleLook.Warm, waves)

        // But not for ever.
        phone.look = { found(violet) }
        phone.wait(15)
        assertEquals(listOf(0L, 0L, 15L, 15L), phone.asked)
        phone.wait(29)
        assertEquals(4, phone.asked.size)
        assertShows(SampleLook.Violet, waves)
    }

    @Test
    fun withoutRoomTheLookIsShownAndOnlyNotKept() = runTest {
        root.writeText("no folder can be made here")
        val phone = Phone(this)
        phone.open(anna)
        assertShows(SampleLook.Violet, lights)
        root.delete()
        phone.wait(15)
        assertShows(SampleLook.Violet, lights)
        assertEquals("kept as soon as there is room", violet, files.look(anna.account))
        assertEquals(lights, files.picture(anna.account, lights)?.decodeToString())
        assertEquals(listOf(lights), phone.fetched)
    }

    @Test
    fun aPictureThatFindsNoRoomLeavesTheKeptOneInPlace() = runTest {
        files.keep(anna.account, violet, lights.encodeToByteArray())
        // Only the new picture finds no room: a folder with something in it stands in its place.
        val taken = File(root, "${anna.account}/$waves.picture")
        File(taken, "something").mkdirs()
        val phone = Phone(this)
        phone.look = { found(warm) }
        phone.open(anna)
        for (ask in 1..3) {
            assertShows(SampleLook.Warm, waves)
            assertEquals("what is kept belongs together", warm.copy(picture = lights), files.look(anna.account))
            assertEquals(lights, files.picture(anna.account, lights)?.decodeToString())
            phone.wait(15)
        }
        taken.deleteRecursively()
        phone.wait(15)
        assertEquals("kept as soon as there is room", warm, files.look(anna.account))
        assertEquals(waves, files.picture(anna.account, waves)?.decodeToString())
        assertNull(files.picture(anna.account, lights))
        assertEquals(listOf(waves), phone.fetched)
    }
}
