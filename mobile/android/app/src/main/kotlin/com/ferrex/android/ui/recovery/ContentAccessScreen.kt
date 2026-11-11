package com.ferrex.android.ui.recovery

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import com.ferrex.android.ui.theme.FerrexDesignTokens
import com.ferrex.presentation.core.ConnectionView

/**
 * Shared Phone/TV surface for a bound session without content access; it shows no cached library
 * or playback data. Its copy is the lifecycle's view, and [actions] render the view's actions.
 */
@Composable
fun ContentAccessScreen(
    view: ConnectionView,
    tv: Boolean = false,
    actions: @Composable () -> Unit,
) {
    Surface(
        modifier = Modifier.fillMaxSize(),
        color = MaterialTheme.colorScheme.background,
        contentColor = MaterialTheme.colorScheme.onBackground,
    ) {
        Box(
            modifier = Modifier
                .fillMaxSize()
                .safeDrawingPadding()
                .padding(
                    horizontal = if (tv) FerrexDesignTokens.Space.ScreenTvHorizontal else FerrexDesignTokens.Space.ScreenPhoneHorizontal,
                    vertical = if (tv) FerrexDesignTokens.Space.ScreenTvVertical else FerrexDesignTokens.Space.ScreenPhoneVertical,
                ),
            contentAlignment = Alignment.Center,
        ) {
            Column(
                modifier = Modifier
                    .widthIn(max = 620.dp)
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(FerrexDesignTokens.Space.Xl),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                Text(
                    text = view.status.short,
                    modifier = Modifier.semantics { heading() },
                    style = MaterialTheme.typography.headlineMedium,
                    textAlign = TextAlign.Center,
                )
                Text(
                    text = view.status.detail,
                    style = MaterialTheme.typography.bodyLarge,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    textAlign = TextAlign.Center,
                )
                actions()
            }
        }
    }
}
