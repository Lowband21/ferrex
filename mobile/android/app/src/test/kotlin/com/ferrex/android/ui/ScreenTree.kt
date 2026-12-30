package com.ferrex.android.ui

import android.view.View
import android.view.ViewGroup
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsOwner
import androidx.core.view.allViews

/** Robolectric's live window list, including dialogs and feedback popups opened after a click. */
@Suppress("UNCHECKED_CAST")
internal fun windowRoots(): List<View> {
    val global = Class.forName("android.view.WindowManagerGlobal")
    return global.getDeclaredField("mViews").apply { isAccessible = true }
        .get(global.getMethod("getInstance").invoke(null)) as List<View>
}

/** Force the same top-down layout on every frame without a list per ViewGroup. */
internal fun View.forceLayoutTree() {
    forceLayout()
    if (this is ViewGroup) {
        for (index in 0 until childCount) getChildAt(index).forceLayoutTree()
    }
}

/** Read the current roots, including after a window or its composition has been replaced. */
internal fun View.composeOwners(): Sequence<SemanticsOwner> =
    allViews.filterIsInstance<RootForTest>().map { it.semanticsOwner }

/** The node and its descendants, in display tree order. */
internal fun SemanticsNode.preorder(): List<SemanticsNode> = buildList {
    fun visit(node: SemanticsNode) {
        add(node)
        node.children.forEach(::visit)
    }
    visit(this@preorder)
}
