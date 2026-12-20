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
    val episodeEditor: EditingEpisodes? = null,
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
/** Staged numbers survive a rotation, but belong only to this draft preview. */
internal data class EditingEpisodes(
    val preview: String, val key: CanonicalSeriesKey, val choice: IncludedEpisodes,
    val season: String = "", val first: String = "", val last: String = "",
) {
    val pending get() = season.isNotBlank() || first.isNotBlank() || last.isNotBlank()
    val windows get() = (choice as? IncludedEpisodes.Only)?.windows.orEmpty()
    val range get() = episodeWindow(season, first, last)
    fun proposal(): IncludedEpisodes.Only? {
        val window = range ?: return null
        return episodeUnion(windows + window).takeIf { it != choice && it.windows.size <= 100 }
    }
    fun apply(inclusion: IncludedEpisodes) = copy(choice = inclusion, season = "", first = "", last = "")
}
