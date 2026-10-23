package com.ferrex.android.core.remote

import kotlinx.serialization.json.*
import org.junit.Test
import org.junit.Assert.*
import kotlin.math.abs

class CorrectionResponseTest {
    @Test fun nativeQuantizedFiftyMsOffsetConvergesWithoutSlowFloorOrRunaway() {
        val bytes=javaClass.getResourceAsStream("/remote/correction-response-v1.json")!!.readBytes()
        val f=Json.parseToJsonElement(bytes.decodeToString()).jsonObject
        fun value(name:String)=f.getValue(name).jsonPrimitive.long
        val step=value("sample_step_us");val quantum=value("native_position_quantum_us")
        for(initial in f.getValue("initial_error_us").jsonArray) {
            var position=10_000_000L-initial.jsonPrimitive.long
            val delay=ArrayDeque<Int>();repeat(value("actuation_delay_samples").toInt()) {delay.addLast(1_000_000)}
            var actualRate=1_000_000;var aligned:Long?=null;var maxAfter=0L
            val boot=Id("00000000-0000-0000-0000-000000000000");val leader=Timeline(boot,0u,10_000_000u,1_000_000)
            val item=Item(boot,Kind.Video);val alignment=NativeAlignment()
            var t=0L
            while(t<value("simulation_us")) {
                val observed=position/quantum*quantum;val error=10_000_000+t-observed
                val native=Session(id=boot,owner_rev=OwnerRev(1u),item=item,rendering=Rendering.Playing,timeline=Timeline(boot,t.toULong(),observed.toULong(),actualRate),role=Role.Follower)
                if(alignment.observe(leader,Rendering.Playing,native,500) && aligned==null) aligned=t
                val rate=correctionRatePpm(error,1_000_000)
                assertTrue(rate in 970_000..1_030_000)
                if(t>=value("aligned_by_us")) maxAfter=maxOf(maxAfter,abs(error))
                delay.addLast(rate);actualRate=delay.removeFirst();position+=step*actualRate/1_000_000;t+=step
            }
            assertTrue("observed46600us offset must not spend six seconds at the correction floor: $aligned",aligned?.let {it<=value("aligned_by_us")}==true)
            assertTrue("native quantization must not run away after real alignment",maxAfter<15_000+quantum)
        }
    }
}
