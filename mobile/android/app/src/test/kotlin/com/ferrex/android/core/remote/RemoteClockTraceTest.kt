package com.ferrex.android.core.remote
import org.junit.Test
import org.junit.Assert.*
import java.util.UUID
class RemoteClockTraceTest {
    private fun id(n: Long)=Id(UUID(0,n).toString())
    @Test fun coreClockTraceMinimumRttWindowDriftAndReset() {
        val clock=RemoteClock();val boot=id(999)
        clock.observe(boot,100,1100,1100,300)
        assertEquals(1900L,clock.server(1000));assertEquals(100L,clock.uncertainty())
        clock.observe(boot,1000,1900,1900,1100)
        clock.reset(id(998));assertNull(clock.server(10))
        clock.observe(id(998),10,30,20,40);assertNull(clock.server(10))
        clock.reset(boot)
        repeat(40) { n -> val t=n*1_000_000L;val offset=1000+n*100L;clock.observe(boot,t,t+offset,t+offset,t+100) }
        assertTrue(clock.server(50_000_000)!!>50_004_000)
        assertEquals(50L,clock.uncertainty())
        clock.observe(boot,50_000_000,51_000_000,51_000_000,50_100_000)
        assertEquals(50L,clock.uncertainty())
    }
    @Test fun clockSaturatesInsteadOfOverflowing() {
        val clock=RemoteClock();clock.observe(id(999),0,Long.MAX_VALUE,Long.MAX_VALUE,0)
        assertEquals(Long.MAX_VALUE,clock.server(Long.MAX_VALUE))
    }
}
