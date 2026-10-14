package com.ferrex.android.navigation

import com.ferrex.android.core.auth.tv.TvAuthorizationLink
import com.google.zxing.qrcode.decoder.Decoder
import com.google.zxing.qrcode.detector.Detector
import org.junit.Assert.*
import org.junit.Test

class TvAuthorizationQrTest {
    @Test fun actualLocallyRenderedModulesDecodeToExactServerAndCodeWithFourModuleQuietZone() {
        val payload = TvAuthorizationLink.encode("10000000-0000-0000-0000-000000000001", "0123ABCD")
        val matrix = tvAuthorizationQrMatrix(payload)
        // The Canvas scales modules to whole display pixels. A one-pixel source module is not
        // the rendered raster and cannot reliably supply the detector's finder-pattern samples.
        val raster = com.google.zxing.common.BitMatrix(matrix.width * 8, matrix.height * 8)
        for (row in 0 until matrix.height) for (column in 0 until matrix.width) if (matrix[column, row]) {
            raster.setRegion(column * 8, row * 8, 8, 8)
        }
        assertEquals(payload, Decoder().decode(Detector(raster).detect().bits).text)
        for (index in 0 until matrix.width) for (edge in 0..3) {
            assertFalse(matrix[index, edge]); assertFalse(matrix[index, matrix.height - 1 - edge])
            assertFalse(matrix[edge, index]); assertFalse(matrix[matrix.width - 1 - edge, index])
        }
        assertEquals("0123ABCD", TvAuthorizationLink.parse(payload)!!.code)
    }
}
