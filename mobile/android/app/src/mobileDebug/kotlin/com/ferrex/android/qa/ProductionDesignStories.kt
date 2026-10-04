package com.ferrex.android.qa

import androidx.compose.runtime.Composable
import com.ferrex.android.ui.qa.VisualQaScenario
import com.ferrex.android.ui.qa.VisualQaScenarioKind

internal fun supportsProductionDesignStory(story: VisualQaScenario): Boolean = story.kind in setOf(
    VisualQaScenarioKind.PhoneHome,
    VisualQaScenarioKind.PhoneMovieDetail,
    VisualQaScenarioKind.PhoneSeriesDetail,
    VisualQaScenarioKind.PhoneSeasonEpisode,
    VisualQaScenarioKind.PhoneRecoveryOfflineStale,
    VisualQaScenarioKind.PhoneDiagnostics,
)

// These stories already invoke production phone composables in the shared QA host.
@Composable
internal fun renderFlavorProductionStory(story: VisualQaScenario, onExit: () -> Unit): Boolean = false
