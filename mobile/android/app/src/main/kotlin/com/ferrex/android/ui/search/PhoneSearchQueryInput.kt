package com.ferrex.android.ui.search

import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue

/** Editing metadata inside Search's existing saveable caller; never a route or request owner. */
internal class PhoneSearchQueryInput(
    initial: TextFieldValue,
    private val current: () -> Boolean,
    focused: Boolean = false,
    ime: Boolean = false,
) {
    var value by mutableStateOf(initial); private set
    var focused by mutableStateOf(focused); private set
    var imeWanted by mutableStateOf(ime); private set
    var restorePending by mutableStateOf(focused); private set
    var widgetFocused by mutableStateOf(false); private set
    private var awaitingIme: Boolean? = null
    private var generation = 0L
    private var disposed = false

    fun admitted() = !disposed && current()
    private fun accepts(widget: Long) = admitted() && widget == generation
    fun beginWidget(): Long {
        generation++
        widgetFocused = false
        restorePending = focused
        return generation
    }
    fun endWidget(widget: Long, windowFocused: Boolean) {
        if (widget != generation) return
        generation++
        widgetFocused = false
        if (windowFocused && current()) retireMetadata()
    }
    fun shouldRestore(widget: Long) = accepts(widget) && restorePending
    fun hasFocus(widget: Long) = accepts(widget) && widgetFocused
    fun change(widget: Long, next: TextFieldValue): Boolean {
        if (!accepts(widget)) return false
        value = next
        return true
    }
    fun focusChanged(widget: Long, next: Boolean, windowFocused: Boolean) {
        if (!accepts(widget) || !next && (!windowFocused || restorePending)) return
        widgetFocused = next
        focused = next
        if (!next) { imeWanted = false; awaitingIme = null }
    }
    fun keyboardChanged(widget: Long, shown: Boolean, windowFocused: Boolean) {
        if (!accepts(widget) || !windowFocused || !widgetFocused || restorePending) return
        // A replacement window may report its old inset until show/hide is applied.
        if (awaitingIme != null && awaitingIme != shown) return
        awaitingIme = null
        imeWanted = shown
    }
    fun finishRestore(widget: Long) {
        if (!hasFocus(widget)) return
        restorePending = false
        awaitingIme = imeWanted
    }
    fun retire(): Boolean {
        if (!admitted()) return false
        retireMetadata()
        return true
    }
    fun clear(): Boolean {
        if (!retire()) return false
        value = TextFieldValue("")
        return true
    }
    private fun retireMetadata() {
        focused = false; widgetFocused = false; imeWanted = false
        restorePending = false; awaitingIme = null
    }
    fun syncExternal(query: String) {
        if (!current()) retireMetadata()
        if (!focused && !restorePending && value.text != query)
            value = TextFieldValue(query, TextRange(query.length))
    }
    // Outgoing route registries are saved after navigation has changed the current caller.
    fun savedFocus() = current() && focused
    fun savedIme() = savedFocus() && imeWanted
    fun dispose() { disposed = true; generation++ }
}

@Composable
internal fun rememberPhoneSearchQueryInput(identity: Any?, query: String, current: () -> Boolean): PhoneSearchQueryInput =
    key("phone-search-query-input", identity) {
        val liveCurrent = rememberUpdatedState(current)
        val saver = remember {
            listSaver<PhoneSearchQueryInput, Any>(save = {
                listOf(with(TextFieldValue.Saver) { save(it.value) }!!, it.savedFocus(), it.savedIme())
            }, restore = {
                TextFieldValue.Saver.restore(it[0])?.let { value ->
                    PhoneSearchQueryInput(value, { liveCurrent.value() }, it[1] as Boolean, it[2] as Boolean)
                }
            })
        }
        val input = rememberSaveable(saver = saver) {
            PhoneSearchQueryInput(TextFieldValue(query, TextRange(query.length)), { liveCurrent.value() })
        }
        SideEffect { input.syncExternal(query) }
        DisposableEffect(input) { onDispose { input.dispose() } }
        input
    }
