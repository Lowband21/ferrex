package com.ferrex.android.navigation

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import com.google.zxing.BarcodeFormat
import com.google.zxing.EncodeHintType
import com.google.zxing.qrcode.QRCodeWriter
import kotlin.math.floor
import kotlin.math.min

internal fun tvAuthorizationQrMatrix(payload: String) = QRCodeWriter().encode(payload, BarcodeFormat.QR_CODE, 0, 0,
    mapOf(EncodeHintType.MARGIN to 4))

/** Local modules only; the supplied payload contains the real server UUID and expiring human code. */
@Composable internal fun TvAuthorizationQr(payload: String, modifier: Modifier) {
    val matrix = remember(payload) { tvAuthorizationQrMatrix(payload) }
    Canvas(modifier.background(Color.White)) {
        val cell = floor(min(size.width, size.height) / matrix.width)
        val x = floor((size.width - cell * matrix.width) / 2)
        val y = floor((size.height - cell * matrix.height) / 2)
        for (row in 0 until matrix.height) for (column in 0 until matrix.width) if (matrix[column, row]) {
            drawRect(Color.Black, Offset(x + column * cell, y + row * cell), Size(cell, cell))
        }
    }
}
