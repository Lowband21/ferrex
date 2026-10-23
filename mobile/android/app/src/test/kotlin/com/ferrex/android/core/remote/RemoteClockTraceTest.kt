package com.ferrex.android.core.remote
import org.junit.Test
import org.junit.Assert.*
import java.util.UUID
class RemoteClockTraceTest {
    private fun id(n: Long)=Id(UUID(0,n).toString())
    @Test fun coreClockTraceMinimumRttWindowDriftResetAndFuture() {
        val clock=RemoteClock();val boot=id(999)
        clock.observe(boot,100,1100,1100,300)
        assertEquals(1900L,clock.server(1000));assertEquals(100L,clock.uncertainty())
        clock.observe(boot,1000,1900,1900,1100)
        val timeline=Timeline(boot,0u,0u,1_000_000)
        val future=clock.future(timeline,2000)!!
        assertTrue(future.anchor_us>clock.server(2000)!!.toULong())
        clock.reset(id(998));assertNull(clock.server(10));assertNull(clock.future(timeline,10))
        clock.observe(id(998),10,30,20,40);assertNull(clock.server(10))
        clock.reset(boot)
        repeat(40) { n -> val t=n*1_000_000L;val offset=1000+n*100L;clock.observe(boot,t,t+offset,t+offset,t+100) }
        assertTrue(clock.server(50_000_000)!!>50_004_000)
        assertEquals(50L,clock.uncertainty())
        clock.observe(boot,50_000_000,51_000_000,51_000_000,50_100_000)
        assertEquals(50L,clock.uncertainty())
    }
    @Test fun nativeMovingTraceRejectsDuplicatesClockMismatchAndUncertaintyOverflow() {
        val boot=id(999);val leader=Timeline(boot,0u,1000u,1_000_000)
        val item=Item(id(1),Kind.Video)
        val sample=Session(id(2),OwnerRev(1u),item,Rendering.Playing,leader,Role.Follower)
        val alignment=NativeAlignment()
        assertFalse(alignment.observe(leader,Rendering.Playing,sample,0))
        assertFalse(alignment.observe(leader,Rendering.Playing,sample,0))
        assertTrue(alignment.observe(leader,Rendering.Playing,sample.copy(timeline=Timeline(boot,100u,1100u,1_000_000)),0))
        assertFalse(alignment.observe(leader,Rendering.Playing,sample.copy(timeline=Timeline(boot,200u,1200u,1_000_000)),Long.MAX_VALUE))
        assertFalse(alignment.observe(leader,Rendering.Playing,sample.copy(timeline=Timeline(id(9),300u,1300u,1_000_000)),0))
        assertFalse(alignment.observe(leader,Rendering.Playing,sample.copy(timeline=Timeline(boot,ULong.MAX_VALUE,ULong.MAX_VALUE,1_000_000)),0))
        val clock=RemoteClock();clock.observe(boot,0,Long.MAX_VALUE,Long.MAX_VALUE,0)
        assertEquals(Long.MAX_VALUE,clock.server(Long.MAX_VALUE))
        assertNull(clock.future(leader.copy(anchor_us=ULong.MAX_VALUE),0))
    }
}
