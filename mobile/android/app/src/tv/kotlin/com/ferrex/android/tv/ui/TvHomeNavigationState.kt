package com.ferrex.android.tv.ui

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlin.reflect.KProperty

/** The existing child route plus an activation fence, including a return to the same Home. */
internal class TvHomeNavigationState(initial: TvHomeChild?) {
    private var route by mutableStateOf(initial)
    val current: TvHomeChild? get() = route
    var visit: Any by mutableStateOf(Any())
        private set
    operator fun getValue(owner: Any?, property: KProperty<*>): TvHomeChild? = route
    operator fun setValue(owner: Any?, property: KProperty<*>, next: TvHomeChild?) {
        if (route != next) { route = next; visit = Any() }
    }
}
