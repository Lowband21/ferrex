package com.ferrex.android.ui.player.cut

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class CutLayoutTest {
    private val sizes = listOf(
        960 to 540, 1280 to 720, 738 to 415, 1920 to 1080, // televisions, also at the largest and smallest scale
        640 to 360, 780 to 360, 915 to 412, 568 to 320, 820 to 340, // phones on their side
        360 to 760, 412 to 915, 320 to 568, 390 to 820, 600 to 960, // and upright
        800 to 1280, 1280 to 800, 673 to 841, 841 to 673, 600 to 600, // tablets, and phones that open
    )

    /** Everything is on the screen, whole, and nothing covers anything else, whatever the size of the letters. */
    @Test fun picturesWordsAndWaysOutNeverMeet() {
        for ((width, height) in sizes) for (aspect in listOf(1.33f, 1.78f, 2.39f, .56f)) for (scale in listOf(.85f, 1f, 1.3f, 2f)) {
            val at = "$width × $height, $aspect, letters $scale"
            val layout = CutLayout(width.toFloat(), height.toFloat(), aspect, scale)
            val past = layout.past
            val next = layout.next
            assertEquals(at, past.width, next.width, .01f)
            assertEquals(at, past.height, next.height, .01f)
            assertTrue("$at: ${past.height}", past.height >= 38)
            assertTrue(at, past.left >= -.5f && next.right <= width + .5f)
            // The ways out are above both pictures, as large as a finger needs them.
            assertTrue("$at: ${past.top}", past.top >= layout.top + CutLayout.TOUCH - .5f)
            assertTrue("$at: ${next.bottom + layout.words} of $height", next.bottom + layout.words <= height + 1f)
            if (layout.stacked) assertTrue(at, next.top >= past.bottom + layout.words - .5f)
            else {
                assertEquals(at, past.right, next.left, .01f) // They share an edge, in the middle.
                assertEquals(at, width / 2f, past.right, .01f)
            }
            layout.earlier?.let {
                assertTrue(at, it.left >= -.5f && it.right <= past.left)
                assertTrue(at, it.width >= 24)
            }
            val single = layout.single
            assertTrue(at, single.left >= -.5f && single.right <= width + .5f && single.top >= 0 && single.bottom <= height)
            assertTrue(at, layout.singleRow >= single.width && layout.singleRow <= width + .5f)
        }
    }

    @Test fun aTelevisionLooksLikeTheDesign() {
        val layout = CutLayout(1366f, 768f)
        assertEquals(630f, layout.past.width, 2f)
        assertEquals(354f, layout.past.height, 2f)
        assertEquals(189f, layout.past.top, 4f)
        assertEquals(683f, layout.next.left, .5f)
        assertEquals(51f, requireNotNull(layout.earlier).width, 2f)
        assertEquals(21.4f, layout.caption, .3f)
        assertEquals(layout.single.width, layout.singleRow, .01f) // One edge for the picture and what is below it.
    }

    @Test fun aNarrowScreenHasOneAboveTheOtherAndNoSliver() {
        val layout = CutLayout(390f, 820f)
        assertTrue(layout.stacked)
        assertNull(layout.earlier)
        assertEquals(390f, layout.past.width, .5f)
        assertTrue(layout.next.top > layout.past.bottom)
    }

    /** A camera on one side moves nothing off the middle. */
    @Test fun thePicturesStillMeetInTheMiddleBesideACamera() {
        val plan = cutPlan(915f, 412f, 1.78f, 1f, CutInsets(48f, 0f, 0f, 0f))
        assertEquals(915f / 2, plan.held.left, .5f)
        assertTrue(plan.left + plan.layout.past.left >= 48f)
        assertTrue(plan.held.right <= 915f - 48f)
        val upright = cutPlan(412f, 915f, 1.78f, 1f, CutInsets(0f, 40f, 0f, 0f))
        assertTrue(upright.top + upright.layout.past.top >= 40f + CutLayout.TOUCH)
        assertTrue(upright.held.bottom + upright.layout.words <= 915f)
    }

    @Test fun aPlaceInPixelsSharesItsEdges() {
        val layout = CutLayout(960f, 540f)
        for (density in listOf(1f, 1.33f, 2f, 2.625f)) {
            val past = layout.past.pixels(density)
            val next = layout.next.pixels(density)
            assertEquals(past.right, next.left)
            assertEquals(past.top, next.top)
            assertEquals(past.bottom, next.bottom)
        }
    }
}
