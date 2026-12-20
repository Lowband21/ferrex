package com.ferrex.android.core.channels

import com.ferrex.android.core.collections.CollectionMediaId
import kotlinx.serialization.json.*
import org.junit.Assert.*
import org.junit.Test

class ChannelLineupInputsTest {
    private val binding = channelBinding()
    private val key = ChannelFormKey(binding, 1, 1)
    private val state = ChannelFeatureState(binding = binding, capabilities = channelCapabilities())
    private val title = CollectionMediaId("movie", CH_MEDIA)
    private fun form(source: FiniteSource) = ChannelAuthoringForm(key, null, ChannelAuthoringDraft.Finite(
        FinitePreviewRequest("Short films", CH_CHANNEL, source = source)))
    private fun ChannelAuthoringForm.change(edit: ChannelFormEdit) = checkNotNull(applyChannelAuthoringFormEdit(this, edit))
    private fun ChannelAuthoringForm.source() = (draft as ChannelAuthoringDraft.Finite).request.source

    @Test fun switchingMethodsPreservesBothInputsAndOnlyValidatesTheActiveOne() {
        val manual = form(FiniteSource.Manual(emptyList())).change(ChannelFormEdit.ManualMedia(listOf(title)))
        val filtered = manual.change(ChannelFormEdit.LineupMethod(true))
            .change(ChannelFormEdit.Match(ChannelFilterField.Title, " Night "))
            .change(ChannelFormEdit.Match(ChannelFilterField.Minutes, "0"))
        assertTrue(channelAuthoringIssues(state, filtered).any { it.code == "channel_filter_runtime_invalid" })
        val restored = filtered.change(ChannelFormEdit.LineupMethod(false))
        assertEquals(manual.source(), restored.source())
        assertTrue(channelAuthoringIssues(state, restored).isEmpty())
        val back = restored.change(ChannelFormEdit.LineupMethod(true))
        assertEquals("0", back.lineup?.minutes)
        val ready = back.change(ChannelFormEdit.Match(ChannelFilterField.Minutes, "90"))
        assertTrue(channelAuthoringIssues(state, ready).isEmpty())
        val clauses = (ready.source() as FiniteSource.Filter).rule.getValue("predicate").jsonObject.getValue("clauses").jsonArray
        assertEquals(listOf("title", "runtime_minutes"), clauses.map { it.jsonObject.getValue("field").jsonPrimitive.content })
        assertEquals(JsonPrimitive("Night"), clauses[0].jsonObject.getValue("value").jsonObject["value"])
        assertEquals(JsonPrimitive(90), clauses[1].jsonObject.getValue("value").jsonObject["value"])
    }

    @Test fun editingAnAdvancedRuleOrAuthoredSourceCannotDiscardUnrepresentedFields() {
        val filters = ChannelLineupInputs(genre = "Comedy", minutes = "45")
        val rule = filters.filter().rule
        assertEquals(filters, form(FiniteSource.Filter(rule)).lineup)
        val unknown = FiniteSource.Filter(JsonObject(rule + ("limit" to buildJsonObject { put("max_items", 5) })))
        for (source in listOf(unknown, FiniteSource.Proposal(CH_OPERATION))) {
            val original = form(source)
            assertNull(original.lineup)
            assertNull(applyChannelAuthoringFormEdit(original, ChannelFormEdit.LineupMethod(false)))
            assertNull(applyChannelAuthoringFormEdit(original, ChannelFormEdit.Match(ChannelFilterField.Minutes, "60")))
            assertEquals(source, original.change(ChannelFormEdit.Title("New name")).source())
        }
    }
}
