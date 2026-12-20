package com.ferrex.android.core.channels

/** Local view state owned by one authority-bound form generation, just like its draft.
 * It is never serialized into a request, receipt, pending-command store or saved definition.
 */
internal data class ChannelAuthoringNavigation(
    val sourceEditor: String? = null,
    val picker: String? = null,
    val pickedSource: ChannelAuthoringSourceSelection? = null,
    val newSettings: ChannelSourceSettings? = null,
    val originalSettings: ChannelSourceSettings? = null,
    val pickerState: ChannelAuthoringPickerState = ChannelAuthoringPickerState(),
    val pickerViewport: ChannelAuthoringViewport = ChannelAuthoringViewport(),
    val settingsViewport: ChannelAuthoringViewport = ChannelAuthoringViewport(),
    val reviewing: Boolean = false,
)

internal data class ChannelAuthoringViewport(val index: Int = 0, val offset: Int = 0)

/** Keep the admitted selection visible even if a later catalog page replaces its read key.
 * Adding it still requires ChannelFeatureAdapter.addPickedSource's current-picker admission.
 */
internal data class ChannelAuthoringSourceSelection(val key: ChannelPickerKey, val option: ChannelSourceOption)

internal data class ChannelAuthoringPickerState(
    val text: String = "",
    val catalog: String = "collections",
    val library: String? = null,
    val seriesId: String? = null,
    val seriesName: String? = null,
    val offset: Int = 0,
)
