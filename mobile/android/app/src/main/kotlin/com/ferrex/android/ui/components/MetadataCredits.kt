package com.ferrex.android.ui.components

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.unit.dp
import com.ferrex.android.R

/** Account credits use packaged artwork. No remote fetch on opening Settings. */
@Composable
fun MetadataCredits() {
    Column(
        modifier = Modifier.padding(vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text("Metadata credits", style = MaterialTheme.typography.titleSmall)
        Image(
            painter = painterResource(R.drawable.tmdb_metadata),
            contentDescription = "The Movie Database",
            modifier = Modifier.background(Color.Black, RoundedCornerShape(6.dp))
                .padding(10.dp).width(124.dp),
        )
        Text(
            "This product uses the TMDB API but is not endorsed or certified by TMDB.",
            style = MaterialTheme.typography.bodySmall,
        )
    }
}
