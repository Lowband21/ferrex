package com.ferrex.android.ui.home

import com.ferrex.android.ui.components.FeedbackKind

/** Scoped intents supplied by the existing Home owner; no new selection or persistence owner. */
internal data class PhoneHomeChannelManagementActions(
    val rowKey: String?,
    val canEdit: Boolean,
    val onChoose: () -> Unit,
    val onRemove: (() -> Unit)? = null,
)

/** Current authorized directory identity. Unavailable choices must not disclose an old title. */
internal data class PhoneHomeChannelChoice(
    val channelId: String,
    val title: String?,
    val subtitle: String?,
    val available: Boolean,
)

/** Controlled input for the approved HP full-height selection composition. Root retains the draft,
 * exact selected order and original Back/apply context. All callbacks require actor-time
 * current-draft/authority checks. Applying selection stages the original Home draft; only the
 * existing Home Save persists it. Unrelated Home edits retain Keep, including unavailable IDs.
 * Initial IDs come only from an understood complete channels_config_v1 management projection,
 * or a deliberately staged complete draft selection. Never initialize from Home source/summary
 * display IDs. Unsupported/absent configuration cannot enable canEdit or canUseSelection.
 * The summary-window bound is never a limit on choices or selection. Empty channels are eligible.
 */
internal data class PhoneHomeChannelSelectionBinding(
    val choices: List<PhoneHomeChannelChoice>,
    val selectedChannelIds: List<String>,
    val canEdit: Boolean,
    val canUseSelection: Boolean,
    val message: String?,
    val messageKind: FeedbackKind,
    val onSelected: (String, Boolean) -> Unit,
    val onMove: (String, Int) -> Unit,
    val onUseSelection: () -> Unit,
    val onBack: () -> Unit,
)
