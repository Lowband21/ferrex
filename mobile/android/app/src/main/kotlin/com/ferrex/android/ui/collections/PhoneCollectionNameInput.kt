package com.ferrex.android.ui.collections

import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue

internal class PhoneCollectionNameInput(val value: TextFieldValue, val change: (TextFieldValue) -> Unit)

/** Only editing metadata is local; the existing name binding remains authoritative for text. */
@Composable
internal fun rememberPhoneCollectionNameInput(
    visitId: String?,
    title: String,
    canEdit: Boolean,
    onChange: (String) -> Unit,
): PhoneCollectionNameInput {
    var value by key("collection-name-input", visitId) {
        rememberSaveable(stateSaver = TextFieldValue.Saver) {
            mutableStateOf(TextFieldValue(title, TextRange(title.length)))
        }
    }
    // A rejected edit or an external owner update must not turn this UI buffer into a draft.
    val rendered = if (value.text == title) value else value.copy(text = title, composition = null)
    SideEffect { value = rendered }
    return PhoneCollectionNameInput(rendered) { next ->
        if (canEdit) {
            value = next
            if (next.text != title) onChange(next.text)
        }
    }
}
